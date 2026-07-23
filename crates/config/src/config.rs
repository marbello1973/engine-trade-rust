use crate::{
    app::AppConfig, binance::BinanceConfig, database::DatabaseConfig, logging::LoggingConfig,
    trading::TradingConfig,
};

use common::traits::Initializable;

pub struct Config {
    pub app: AppConfig,
    pub binance: BinanceConfig,
    pub database: DatabaseConfig,
    pub logging: LoggingConfig,
    pub trading: TradingConfig,
}

impl Initializable for Config {
    fn initialize(&mut self) -> Result<(), common::error::EngineError> {
        println!("Config inicializado");
        Ok(())
    }
}

impl Config {
    pub fn new() -> Self {
        Self {
            app: AppConfig {},
            binance: BinanceConfig {},
            database: DatabaseConfig {},
            logging: LoggingConfig {},
            trading: TradingConfig {},
        }
    }
}
