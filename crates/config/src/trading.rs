use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::Deserialize;


/// Configuración operativa de la estrategia y parámetros de trading. 
#[derive(Debug, Clone, Deserialize)] 
pub struct TradingConfig { 
    /// Entorno de ejecución: "mock" | "testnet" | "mainnet" 
    pub environment: String, 
    /// Comisión por operación (ej. 0.001 = 0.1%) 
    pub taker_fee_rate: Decimal, 
    /// Umbral mínimo de beneficio neto para ejecutar una orden 
    pub min_profit_threshold: Decimal, 
    /// Capital inicial por ciclo en USDT 
    pub initial_capital: Decimal, 
}

impl Default for TradingConfig {
    fn default() -> Self {
        Self { 
            environment: "mock".to_string(), 
            taker_fee_rate: dec!(0.001), 
            min_profit_threshold: dec!(0.0001), 
            initial_capital: dec!(500.0) 
        }
    }
}

