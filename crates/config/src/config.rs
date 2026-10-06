use crate::binance::BinanceConfig;
use crate::trading::TradingConfig;
use common::error::EngineError;
use common::traits::Initializable;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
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
            // A-8: fallback = 0.005 (0.5%), alineado con el .env. Un 0.0001
            // no cubre ni la fee de una pata (0.075%) y aprobaría ráfagas
            // pérdida si la variable desaparece.
            .unwrap_or_else(|| Decimal::new(5, 3)); // 0.005
        let initial_capital = env::var("TRADING_INITIAL_CAPITAL")
            .ok()
            .and_then(|v| Decimal::from_str(&v).ok())
            .unwrap_or_else(|| Decimal::new(500, 0)); // 500.0
        let max_drawdown_pct = env::var("TRADING_MAX_DRAWDOWN_PCT")
            .ok()
            .and_then(|v| Decimal::from_str(&v).ok())
            .unwrap_or(dec!(0.03));
        let cooldown_secs = env::var("TRADING_COOLDOWN_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(30);
        let auto_burst_cooldown_secs = env::var("TRADING_AUTO_BURST_COOLDOWN_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(5); // default de RiskConfig (5s)
        let ticker_max_age_ms = env::var("TRADING_TICKER_MAX_AGE_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(5_000); // 5s de frescura máxima (§6/§14 segunda etapa)
        let max_slippage_tolerance = env::var("TRADING_MAX_SLIPPAGE_TOLERANCE")
            .ok()
            .and_then(|v| Decimal::from_str(&v).ok())
            .unwrap_or(dec!(0.005)); // 0.005 = 0.5% (PASO 7)
        let max_order_amount = env::var("TRADING_MAX_ORDER_AMOUNT")
            .ok()
            .and_then(|v| Decimal::from_str(&v).ok())
            .unwrap_or(dec!(1000.0)); // tope por ráfaga (PASO 7)

        let api_key = env::var("BINANCE_API_KEY").unwrap_or_default();
        let secret_key = env::var("BINANCE_SECRET_KEY").unwrap_or_default();
        let rest_url =
            env::var("BINANCE_REST_URL").unwrap_or_else(|_| "https://api.binance.com".to_string());
        let ws_url = env::var("BINANCE_WS_URL")
            .unwrap_or_else(|_| "wss://stream.binance.com:9443/ws".to_string());

        Self {
            initialized: false,
            trading: TradingConfig {
                environment,
                taker_fee_rate,
                min_profit_threshold,
                initial_capital,
                max_drawdown_pct,
                cooldown_secs,
                auto_burst_cooldown_secs,
                ticker_max_age_ms,
                max_slippage_tolerance,
                max_order_amount,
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
        if crate::environment::is_testnet(&self.trading.environment) {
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
