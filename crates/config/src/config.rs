use crate::binance::BinanceConfig;
use crate::trading::TradingConfig;
use common::error::EngineError;
use common::traits::Initializable;
use rust_decimal::Decimal;
use serde::Deserialize;
use std::{env, str::FromStr};

/// Configuración global unificada de la aplicación.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Config {
    pub initialized: bool,
    pub trading: TradingConfig,
    pub binance: BinanceConfig,
}

impl Config {
    pub fn new() -> Self {
        match dotenvy::dotenv() {
            Ok(path) => tracing::info!("✅ Archivo .env cargado correctamente desde: {:?}", path),
            Err(err) => tracing::warn!("❌ Error cargando .env: {:?}", err),
        }

        let environment = env::var("TRADING_ENVIRONMENT").unwrap_or_else(|_| "mock".to_string());
        let taker_fee_rate = env::var("TRADING_TAKER_FEE_RATE")
            .ok()
            .and_then(|v| Decimal::from_str(&v).ok())
            .unwrap_or_else(|| Decimal::new(1, 3));
        let min_profit_threshold = env::var("TRADING_MIN_PROFIT_THRESHOLD")
            .ok()
            .and_then(|v| Decimal::from_str(&v).ok())
            .unwrap_or_else(|| Decimal::new(1, 4)); // 0.0001 
        let initial_capital = env::var("TRADING_INITIAL_CAPITAL")
            .ok()
            .and_then(|v| Decimal::from_str(&v).ok())
            .unwrap_or_else(|| Decimal::new(500, 0)); // 500.0

        let api_key = env::var("BINANCE_API_KEY").unwrap_or_default();
        let secret_key = env::var("BINANCE_SECRET_KEY").unwrap_or_default();
        let rest_url = env::var("BINANCE_REST_URL")
            .unwrap_or_else(|_| "https://testnet.binance.vision".to_string());
        let ws_url = env::var("BINANCE_WS_URL")
            .unwrap_or_else(|_| "wss://stream.testnet.binance.vision".to_string());

        Self {
            initialized: false,
            trading: TradingConfig {
                environment,
                taker_fee_rate,
                min_profit_threshold,
                initial_capital,
            },
            binance: BinanceConfig {
                api_key,
                secret_key,
                rest_url,
                ws_url,
            },
        }
    }
}

impl Initializable for Config {
    fn initialize(&mut self) -> Result<(), EngineError> {
        if self.initialized {
            return Ok(());
        }
        // 3\. Validación Fail-Fast para el entorno Testnet
        if self.trading.environment.to_lowercase() == "testnet" {
            if self.binance.api_key.trim().is_empty() || self.binance.secret_key.trim().is_empty() {
                tracing::error!(
                    " Error de Configuración: El entorno está configurado como 'testnet', pero BINANCE_API_KEY o BINANCE_SECRET_KEY no están definidas en el .env ni en el sistema."
                );
                return Err(EngineError::InvalidStateTransition);
            }
        }
        self.initialized = true;
        Ok(())
    }
}
