///! Motor principal del sistema
use crate::{EngineBuilder, EngineState};

use common::{error::EngineError, traits::Initializable};
use exchange::{ExecutionClient, MarketDataClient, MockExchange, OrderBookTicker};
use models::{
    order::Order, 
    order_side::OrderSide, 
    quantity::Quantity, 
};
use risk::{risk::RiskDecision, Risk};
use config::Config;
use logger::Logger;
use storage::{ArbitrageRecord, Storage};
use strategy::strategy::{Strategy, ArbitragePath};
use rust_decimal::Decimal;

/// Orquestador central del bot de trading.
/// Utiliza genéricos M (MarketData) y E (Execution) para desvincularse
/// de un exchange específico (Clean Architecture).

pub struct Engine<M, E> where M: MarketDataClient, E: ExecutionClient {
    state: EngineState,
    config: Config,
    logger: Logger,
    storage: Storage,
    strategy: Strategy,
    risk: Risk,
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

impl<M, E> Engine<M, E> where M: MarketDataClient, E: ExecutionClient {
    /// Crea una nueva instancia del motor
    pub fn new(
        config: Config, 
        logger: Logger, 
        storage: Storage, 
        strategy: Strategy, 
        risk: Risk, 
        market_data: M, 
        execution: E,
    ) -> Self {
        Self {
            state: EngineState::Created,
            config,
            logger,
            storage,
            strategy,
            risk,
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

    /// Detiene el motor de forma controlada.
    pub fn stop(&mut self) -> Result<(), EngineError> {
        self.state = EngineState::Stopped;
        Ok(())
    }

    /// Executa un ciclo (tick) completo de inspección, análisis y ejecución.
    ///
    /// 1\. Consulta precios -&gt; 2\. Evalúa Estrategia -&gt; 3\. Filtra por Riesgo -&gt; 4\. Emite Orden
    pub fn tick(
        &mut self, 
        path: ArbitragePath, 
        initial_amount: Decimal
    ) -> Result<Option<TriangularExecutionResult>, EngineError> {
        if self.state != EngineState::Running {
            return Err(EngineError::InvalidStateTransition);
        }

        // Paso 1: Consultar precios en tiempo real para las 3 patas del triángulo
        let ticker1 = self.market_data.get_ticker(&path.leg1)?;
        let ticker2 = self.market_data.get_ticker(&path.leg2)?;
        let ticker3 = self.market_data.get_ticker(&path.leg3)?; 

        // Calcular las TASAS REALES DE CONVERSIÓN para multiplicar en evaluate\_triangular\_cycle:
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
        ){
            if let RiskDecision::Approved = self.risk.evaluate_opportunity(&opportunity) {
                // Factor de comisión extraído dinámicamente de la configuración
                let fee_factor = Decimal::ONE - self.config.trading.taker_fee_rate;
                
                // --- PATA 1: Comprar BTC con USDT (BTCUSDT) ---
                let qty1 = initial_amount;
                let order1 = Order::new(
                    path.leg1.clone(),
                    ticker1.ask_price,
                    Quantity::new(qty1)?,
                    OrderSide::Buy
                );
                let executed_order1 = self.execution.place_order(order1)?;
                let btc_obtained = (initial_amount * rate1) * fee_factor;
                
                // --- PATA 2: Comprar ETH con BTC (ETHBTC) ---
                let qty2 = btc_obtained;
                let order2 = Order::new(
                    path.leg2.clone(),
                    ticker2.ask_price,
                    Quantity::new(qty2)?,
                    OrderSide::Buy
                );
                let executed_order2 = self.execution.place_order(order2)?;
                let eth_obtained = (btc_obtained * rate2) * fee_factor;
            
                // --- PATA 3: Vender ETH por USDT (ETHUSDT) ---
                let qty3 = eth_obtained;
                let order3 = Order::new(
                    path.leg3.clone(),
                    ticker3.bid_price,
                    Quantity::new(qty3)?,
                    OrderSide::Sell
                );
                let executed_order3 = self.execution.place_order(order3)?;
                let final_usdt = (eth_obtained * rate3) * fee_factor;
                
                let net_profit = final_usdt - initial_amount;

                let record = ArbitrageRecord {
                    id: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                    timestamp_epoch_secs: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                    path_symbol: format!("{}-{}-{}", path.leg1.as_str(), path.leg2.as_str(), path.leg3.as_str()),
                    initial_amount,
                    final_amount: final_usdt,
                    net_profit,               
                };
                let _ = self.storage.save_record(&record);

                return Ok(Some(TriangularExecutionResult { 
                    order_leg1: executed_order1, 
                    order_leg2: executed_order2, 
                    order_leg3: executed_order3, 
                    initial_amount, 
                    final_amount: final_usdt, 
                    net_profit 
                }));
            }
        }
        Ok(None)
    }

    /// Devuelve una referencia de solo lectura al Storage interno 
    pub fn storage(&self) -> &Storage { &self.storage } 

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
    use models::{
        price::Price,
        symbol::Symbol,
    };
    use common::error::EngineError;
    use exchange::OrderBookTicker;
    use rust_decimal_macros::dec;

    fn create_test_engine() -> Engine<MockExchange, MockExchange> {
        let mock1 = MockExchange::new();
        let mock2 = MockExchange::new();
        Engine::new(
            Config::new(),
            Logger::new(),
            Storage::new(),
            Strategy::default(),
            Risk::default(),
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
        let leg1 = Symbol::new("BTCUSDT").unwrap();
        let leg2 = Symbol::new("ETHUSDT").unwrap();
        let leg3 = Symbol::new("ETHBTC").unwrap();

        let mut mock_market = MockExchange::new();

        mock_market.set_ticker(OrderBookTicker {
            symbol: leg1.clone(),
            bid_price: Price::new(dec!(5000.0)).unwrap(),
            bid_quantity: Quantity::new(dec!(10.0)).unwrap(),
            ask_price: Price::new(dec!(0.02)).unwrap(),
            ask_quantity: Quantity::new(dec!(10.0)).unwrap(),
        });

        mock_market.set_ticker(OrderBookTicker {
            symbol: leg2.clone(),
            bid_price: Price::new(dec!(15.0)).unwrap(),
            bid_quantity: Quantity::new(dec!(100.0)).unwrap(),
            ask_price: Price::new(dec!(16.005)).unwrap(),
            ask_quantity: Quantity::new(dec!(100.0)).unwrap(),
        });

        mock_market.set_ticker(OrderBookTicker {
            symbol: leg3.clone(),
            bid_price: Price::new(dec!(35.003)).unwrap(),
            bid_quantity: Quantity::new(dec!(1000.0)).unwrap(),
            ask_price: Price::new(dec!(36.0031)).unwrap(),
            ask_quantity: Quantity::new(dec!(1000.0)).unwrap(),
        });

        let mock_exec = MockExchange::new();

        let mut engine = Engine::new(
            Config::new(),
            Logger::new(),
            Storage::new(),
            Strategy::default(),
            Risk::default(),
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
        let result = engine.tick(path, dec!(500.0))?;
        assert!(result.is_some());
        Ok(())
    }
}




 