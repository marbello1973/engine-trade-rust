///! Motor principal del sistema
use crate::{EngineBuilder, EngineState};

use common::{error::EngineError, traits::Initializable};
use config::Config;
use exchange::{ExecutionClient, MarketDataClient, MockExchange, OrderBookTicker};
use logger::Logger;
use models::{order::Order, order_side::OrderSide, quantity::Quantity};
use risk::{RiskManager, risk::RiskDecision};
use rust_decimal::Decimal;
use storage::Storage;
use strategy::strategy::{ArbitrageOpportunity, ArbitragePath, Strategy};

/// Orquestador central del bot de trading.
/// Utiliza genéricos M (MarketData) y E (Execution) para desvincularse
/// de un exchange específico (Clean Architecture).

pub struct Engine<M, E>
where
    M: MarketDataClient,
    E: ExecutionClient,
{
    state: EngineState,
    config: Config,
    logger: Logger,
    storage: Storage,
    strategy: Strategy,
    market_data: M,
    execution: E,
}
#[derive(Debug, Clone)]
pub struct TriangularExecutionResult {
    pub order_leg1: Order,
    pub order_leg2: Order,
    pub order_leg3: Order,
    pub initial_amount: Decimal,
    pub final_amount: Decimal,
    pub net_profit: Decimal,
}

impl<M, E> Engine<M, E>
where
    M: MarketDataClient,
    E: ExecutionClient,
{
    /// Crea una nueva instancia del motor.
    ///
    /// El motor **no posee** un `RiskManager` propio: el riesgo (circuit breaker,
    /// cooldowns, topes) es estado de sesión de quien lo orquesta (la TUI) y se
    /// pasa en cada llamada a [`Engine::tick`], evitando instancias desincronizadas.
    pub fn new(
        config: Config,
        logger: Logger,
        storage: Storage,
        strategy: Strategy,
        market_data: M,
        execution: E,
    ) -> Self {
        Self {
            state: EngineState::Created,
            config,
            logger,
            storage,
            strategy,
            market_data,
            execution,
        }
    }

    pub fn run(&mut self) -> Result<(), EngineError> {
        match self.state {
            EngineState::Ready => {
                self.state = EngineState::Running;
                tracing::info!("Trading Engine iniciado.");
                Ok(())
            }
            _ => {
                tracing::info!(
                    "No es posible iniciar motor desde el estado {:?}...",
                    self.state
                );
                Err(EngineError::InvalidStateTransition)
            }
        }
    }

    pub fn initialize(&mut self) -> Result<(), EngineError> {
        self.state = EngineState::Initializing;
        self.logger.initialize()?;
        self.storage.initialize()?;
        self.config.initialize()?;
        self.state = EngineState::Ready;
        Ok(())
    }

    /// Devuelve el estado actual del motor
    pub fn state(&self) -> EngineState {
        self.state
    }

    /// Devuelve un builder para crear una instancia del motor
    pub fn builder() -> EngineBuilder<MockExchange, MockExchange> {
        EngineBuilder::new()
    }

    /// Executa un ciclo (tick) completo de inspección, análisis y ejecución.
    ///
    /// 1\. Consulta precios -&gt; 2\. Evalúa Estrategia -&gt; 3\. Filtra por Riesgo -&gt; 4\. Emite Orden
    ///
    /// `risk` es el gestor **autoridad** (única instancia, propiedad del llamante):
    /// así el motor siempre ve el estado real de CB/cooldown en lugar de un
    /// duplicado cuyo estado nunca se actualizaba.
    pub fn tick(
        &mut self,
        path: ArbitragePath,
        initial_amount: Decimal,
        risk: &RiskManager,
    ) -> Result<Option<TriangularExecutionResult>, EngineError> {
        if self.state != EngineState::Running {
            return Err(EngineError::InvalidStateTransition);
        }

        // Paso 1: Consultar precios en tiempo real para las 3 patas del triángulo
        let ticker1 = self.market_data.get_ticker(&path.leg1)?;
        let ticker2 = self.market_data.get_ticker(&path.leg2)?;
        let ticker3 = self.market_data.get_ticker(&path.leg3)?;

        // Calcular las TASAS REALES DE CONVERSIÓN para multiplicar en evaluate\_triangular\_cycle:
        // SENTIDO ÚNICO (directa USDT→BTC→ETH→USDT): patrón fijo
        // compra/compra/venta — 1/ask, 1/ask, bid. La ruta inversa NO está
        // soportada aquí ni en burst (ver dominio `path` y tests T8).
        let rate1 = Decimal::ONE / ticker1.ask_price.value(); // USDT -&gt; BTC (1 / Ask) 
        let rate2 = Decimal::ONE / ticker2.ask_price.value(); // BTC -&gt; ETH (1 / Ask) 
        let rate3 = ticker3.bid_price.value(); // ETH -&gt; USDT (Bid directo)

        // Paso 2: Evaluar la rentabilidad del ciclo con la Estrategia
        if let Some(opportunity) = self.strategy.evaluate_triangular_cycle(
            path.clone(),
            initial_amount,
            rate1,
            rate2,
            rate3,
        ) {
            if let RiskDecision::Approved = risk.evaluate_opportunity(&opportunity) {
                // Factor de comisión extraído dinámicamente de la configuración
                let fee_factor = domain::cycle::fee_factor(self.config.trading.taker_fee_rate);

                // --- PATA 1: Comprar BTC con USDT (BTCUSDT) ---
                // A-7/M-1: la cantidad de la orden va en la BASE que se compra
                // (initial × rate1 = initial / ask); el costo en USDT es
                // cantidad × precio y no puede superar `initial_amount`.
                let qty1 = initial_amount * rate1;
                let order1 = Order::new(
                    path.leg1.clone(),
                    ticker1.ask_price,
                    Quantity::new(qty1)?,
                    OrderSide::Buy,
                );
                let executed_order1 = self.execution.place_order(order1)?;
                let btc_obtained = (initial_amount * rate1) * fee_factor;

                // --- PATA 2: Comprar ETH con BTC (ETHBTC) ---
                // A-7/M-1: cantidad en ETH (BTC neto × rate2 = / ask); el
                // costo en BTC es cantidad × precio ≈ `btc_obtained`.
                let qty2 = btc_obtained * rate2;
                let order2 = Order::new(
                    path.leg2.clone(),
                    ticker2.ask_price,
                    Quantity::new(qty2)?,
                    OrderSide::Buy,
                );
                let executed_order2 = self.execution.place_order(order2)?;
                let eth_obtained = (btc_obtained * rate2) * fee_factor;

                // --- PATA 3: Vender ETH por USDT (ETHUSDT) ---
                let qty3 = eth_obtained;
                let order3 = Order::new(
                    path.leg3.clone(),
                    ticker3.bid_price,
                    Quantity::new(qty3)?,
                    OrderSide::Sell,
                );
                let executed_order3 = self.execution.place_order(order3)?;
                let final_usdt = (eth_obtained * rate3) * fee_factor;

                let net_profit = final_usdt - initial_amount;

                // A-6: aquí NO se guarda en arbitrage_history.jsonl: tick decide
                // con números teóricos y su "ejecución" interna es un stub. El
                // historial se escribe únicamente desde ráfagas REALES
                // (burst::BurstCompleted, con Δ de cartera).
                return Ok(Some(TriangularExecutionResult {
                    order_leg1: executed_order1,
                    order_leg2: executed_order2,
                    order_leg3: executed_order3,
                    initial_amount,
                    final_amount: final_usdt,
                    net_profit,
                }));
            }
        }
        Ok(None)
    }

    /// Evalúa el ciclo con los precios actuales (tickers → rates → estrategia)
    /// **sin ejecutar órdenes**. Es el gate de rentabilidad de los disparos
    /// manuales (`T`/`F`) de la TUI; el trigger automático sigue usando `tick`.
    /// Devuelve `None` si el ciclo no supera el umbral o si falta algún precio.
    pub fn evaluate(
        &mut self,
        path: &ArbitragePath,
        initial_amount: Decimal,
    ) -> Result<Option<ArbitrageOpportunity>, EngineError> {
        if self.state != EngineState::Running {
            return Err(EngineError::InvalidStateTransition);
        }

        let ticker1 = self.market_data.get_ticker(&path.leg1)?;
        let ticker2 = self.market_data.get_ticker(&path.leg2)?;
        let ticker3 = self.market_data.get_ticker(&path.leg3)?;

        // Sin precio todavía: no se evalúa (evita además división por cero)
        if ticker1.ask_price.value() <= Decimal::ZERO
            || ticker2.ask_price.value() <= Decimal::ZERO
            || ticker3.bid_price.value() <= Decimal::ZERO
        {
            return Ok(None);
        }

        let rate1 = Decimal::ONE / ticker1.ask_price.value(); // USDT -> BTC (1 / Ask)
        let rate2 = Decimal::ONE / ticker2.ask_price.value(); // BTC -> ETH (1 / Ask)
        let rate3 = ticker3.bid_price.value(); // ETH -> USDT (Bid directo)

        Ok(self.strategy.evaluate_triangular_cycle(
            path.clone(),
            initial_amount,
            rate1,
            rate2,
            rate3,
        ))
    }

    /// Devuelve una referencia de solo lectura al Storage interno
    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    pub fn market_data_mut(&mut self) -> &mut M {
        &mut self.market_data
    }

    /// Permite a la TUI o clientes externos actualizar un ticker en MarketData
    pub fn update_ticker(&mut self, ticker: OrderBookTicker) -> Result<(), EngineError> {
        self.market_data.update_ticker(ticker)
    }

    /// Retorna \`true\` si el estado actual del motor es Running
    pub fn is_running(&self) -> bool {
        self.state == EngineState::Running
    }
}

/// Tests
#[cfg(test)]
mod tests {
    use super::*;
    use common::error::EngineError;
    use exchange::OrderBookTicker;
    use models::{price::Price, symbol::Symbol};
    use rust_decimal_macros::dec;

    fn create_test_engine() -> Engine<MockExchange, MockExchange> {
        let mock1 = MockExchange::new();
        let mock2 = MockExchange::new();
        Engine::new(
            Config::new(),
            Logger::new(),
            Storage::new(),
            Strategy::default(),
            mock1,
            mock2,
        )
    }

    #[test]
    fn engine_starts_in_created_state() {
        let engine = create_test_engine();
        assert_eq!(engine.state(), EngineState::Created);
    }

    #[test]
    fn engine_initializes_and_runs_correctly() -> Result<(), EngineError> {
        let mut engine = create_test_engine();
        engine.initialize()?;
        assert_eq!(engine.state(), EngineState::Ready);

        engine.run()?;
        assert_eq!(engine.state(), EngineState::Running);
        Ok(())
    }

    #[test]
    fn engine_executes_triangular_arbitrage_tick() -> Result<(), EngineError> {
        // Triángulo REAL de producción: USDT → BTC → ETH → USDT
        // (leg2 = ETHBTC es el cruce BTC→ETH; leg3 = ETHUSDT es la venta).
        let leg1 = Symbol::new("BTCUSDT").unwrap();
        let leg2 = Symbol::new("ETHBTC").unwrap();
        let leg3 = Symbol::new("ETHUSDT").unwrap();

        let mut mock_market = MockExchange::new();

        mock_market.set_ticker(OrderBookTicker {
            symbol: leg1.clone(),
            bid_price: Price::new(dec!(49990.0)).unwrap(),
            bid_quantity: Quantity::new(dec!(10.0)).unwrap(),
            ask_price: Price::new(dec!(50000.0)).unwrap(),
            ask_quantity: Quantity::new(dec!(10.0)).unwrap(),
        });

        mock_market.set_ticker(OrderBookTicker {
            symbol: leg2.clone(),
            bid_price: Price::new(dec!(0.031)).unwrap(),
            bid_quantity: Quantity::new(dec!(100.0)).unwrap(),
            ask_price: Price::new(dec!(0.032)).unwrap(),
            ask_quantity: Quantity::new(dec!(100.0)).unwrap(),
        });

        mock_market.set_ticker(OrderBookTicker {
            symbol: leg3.clone(),
            bid_price: Price::new(dec!(1650.0)).unwrap(),
            bid_quantity: Quantity::new(dec!(1000.0)).unwrap(),
            ask_price: Price::new(dec!(1660.0)).unwrap(),
            ask_quantity: Quantity::new(dec!(1000.0)).unwrap(),
        });

        // A-7: el simulador exige saldo real para llenar órdenes: se siembra
        // con el capital del test (13.93 USDT) y la MISMA comisión taker que
        // usa la matemática del motor (los saldos reconcilian con la teoría).
        let config = Config::new();
        let mut mock_exec = MockExchange::new();
        mock_exec.with_taker_fee(config.trading.taker_fee_rate);
        mock_exec.seed_balance("USDT", dec!(13.93));

        let mut engine = Engine::new(
            config,
            Logger::new(),
            Storage::new(),
            Strategy::default(),
            mock_market,
            mock_exec,
        );

        engine.initialize()?;
        engine.run()?;

        let path = ArbitragePath {
            leg1: leg1.clone(),
            leg2: leg2.clone(),
            leg3: leg3.clone(),
        };
        let risk = RiskManager::default();
        let result = engine.tick(path, dec!(13.93), &risk)?;
        assert!(result.is_some());
        Ok(())
    }
}
