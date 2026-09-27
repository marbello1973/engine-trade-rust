use common::error::EngineError;
use config::Config;
use engine::Engine;
use exchange::{MockExchange, OrderBookTicker};
use logger::Logger;
use models::{Price, Quantity, Symbol};
use risk::Risk;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
//use std::{thread, time::Duration};
use storage::Storage;
use strategy::strategy::{ArbitragePath, Strategy};

pub struct App {
    engine: Engine<MockExchange, MockExchange>,
    path: ArbitragePath,
    pub initial_amount: Decimal,
    pub cycle_count: u64, 
    pub is_running: bool, 
    pub accumulated_profit: Decimal, 
    pub executed_orders_count: u64, 
    pub ticker_prices: [String; 3], 
    pub logs: Vec<String>,
}

impl App {
    pub fn new() -> Result<Self, EngineError> {
        tracing::info!("==================================================");
        tracing::info!("   ENGINE TRADE RUST - ARBITRAGE BOT SIMULATOR    ");
        tracing::info!("==================================================\n");

        // 1. Instanciar infraestructura y componentes
        let config = Config::new();
        let logger = Logger::new();
        let storage = Storage::new();
        let strategy = Strategy::default();
        let risk = Risk::default();

        // 2. Definir los símbolos del triángulo de arbitraje
        let leg1 = Symbol::new("BTCUSDT")?;
        let leg2 = Symbol::new("ETHBTC")?;
        let leg3 = Symbol::new("ETHUSDT")?;

        let path = ArbitragePath {
            leg1,
            leg2,
            leg3,
        };

        // 3. Construir e inicializar el Motor mediante EngineBuilder
        let mut engine = Engine::<MockExchange, MockExchange>::builder()
            .with_config(config)
            .with_logger(logger)
            .with_storage(storage)
            .with_strategy(strategy)
            .with_risk(risk)
            .build();

        engine.initialize()?;
        engine.run()?;

        Ok(Self {
            engine,
            path,
            initial_amount: dec!(500.0),
            cycle_count: 0, 
            is_running: true, 
            accumulated_profit: dec!(0.0), 
            executed_orders_count: 0, 
            ticker_prices: ["0.00".to_string(), "0.00".to_string(), "0.00".to_string()], 
            logs: vec!["Sistema inicializado. Esperando datos de mercado...".to_string()],
        })
    }



    pub fn tick(&mut self) -> Result<(), EngineError> {
        if !self.is_running {
            return Ok(());
        };

        //println!("\n-> Entrando en el bucle continuo de monitoreo de mercado...");
        //println!("-> Simulación en curso. Presiona Ctrl+C para finalizar.\n");

        self.cycle_count += 1;

        let (rate1, rate2, rate3) = if self.cycle_count % 3 == 0 {
            (dec!(0.02), dec!(15.0), dec!(3.42)) 
        } else {
            (dec!(0.02), dec!(15.0), dec!(3.3333))
        };

        self.ticker_prices = [rate1.to_string(), rate2.to_string(), rate3.to_string()];

        self.engine.market_data_mut().set_ticker(OrderBookTicker {
            symbol: self.path.leg1.clone(),
            bid_price: Price::new(dec!(50000.0))?,
            bid_quantity: Quantity::new(dec!(10.0))?,
            ask_price: Price::new(rate1)?,
            ask_quantity: Quantity::new(dec!(10.0))?,
        });

        self.engine.market_data_mut().set_ticker(OrderBookTicker {
            symbol: self.path.leg2.clone(),
            bid_price: Price::new(rate2)?,
            bid_quantity: Quantity::new(dec!(100.0))?,
            ask_price: Price::new(dec!(16.0))?,
            ask_quantity: Quantity::new(dec!(100.0))?,
        });

        self.engine.market_data_mut().set_ticker(OrderBookTicker {
            symbol: self.path.leg3.clone(),
            bid_price: Price::new(rate3)?,
            bid_quantity: Quantity::new(dec!(1000.0))?,
            ask_price: Price::new(dec!(36.0))?,
            ask_quantity: Quantity::new(dec!(1000.0))?,
        });

        match self.engine.tick(self.path.clone(), self.initial_amount) {
            Ok(Some(result)) => {
                self.executed_orders_count += 3;
                self.accumulated_profit += result.net_profit;
                self.logs.push(format!( 
                    "🚀 [CICLO #{}] TRIÁNGULO EJECUTADO | Ganancia Neta: +{:.4} USDT",
                    self.cycle_count, result.net_profit
                ));
                self.logs.push(format!( 
                    " ├── 1. {} @ {} | 2. {} @ {} | 3. {} @ {}", 
                    result.order_leg1.symbol().as_str(), 
                    result.order_leg1.price().value(), 
                    result.order_leg2.symbol().as_str(), 
                    result.order_leg2.price().value(), 
                    result.order_leg3.symbol().as_str(), 
                    result.order_leg3.price().value(), 
                ));
            }
            Ok(None) => {
                if self.cycle_count % 5 == 0 {
                    self.logs.push(format!( 
                        "⏳ [Ciclo #{}] Mercado evaluado. Sin oportunidades rentables.", 
                        self.cycle_count 
                    ));
                }
            }
            Err(err) => {
                self.logs.push(format!(
                    "❌ Error en ciclo #{}: {:?}", 
                    self.cycle_count, err
                ));
            }
        }
        Ok(())
    }
}
