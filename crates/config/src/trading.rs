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
    /// Drawdown máximo mostrado en los mensajes de protección (el valor efectivo
    /// del circuit breaker vive en `RiskConfig::default()`, ver AGENTS.md).
    pub max_drawdown_pct: Decimal,
    /// Cooldown tras rollback mostrado en los mensajes de protección (el valor
    /// efectivo vive en `RiskConfig::default()`, ver AGENTS.md).
    pub cooldown_secs: u64,
    /// Cooldown entre ráfagas automáticas consecutivas (segundos). Es el único
    /// de esta familia que sí es **efectivo**: `App::new` lo pasa al `RiskConfig`
    /// del `RiskManager` (default 5 si no hay `TRADING_AUTO_BURST_COOLDOWN_SECS`).
    pub auto_burst_cooldown_secs: u64,
    /// Frescura máxima de un bookTicker en ms (§6/§14 de la segunda etapa;
    /// `TRADING_TICKER_MAX_AGE_MS`, default 5000). Un ticker más viejo se
    /// rechaza con motivo `STALE_TICKER`.
    pub ticker_max_age_ms: u64,
    /// Tolerancia máxima de slippage por pata (`TRADING_MAX_SLIPPAGE_TOLERANCE`,
    /// default 0.005 = 0.5%). Efectiva: `App::new` la pasa al `RiskConfig` y
    /// de ahí la leen la revalidación y `check_fill_slippage` (PASO 7).
    pub max_slippage_tolerance: Decimal,
    /// Tamaño MÁXIMO por ráfaga en USDT (`TRADING_MAX_ORDER_AMOUNT`, default
    /// 1000). Efectivo: el sizing LIVE usa `min(saldo, este valor)` — con
    /// 13.93 USDT de saldo manda el saldo, con saldo grande manda el tope
    /// (PASO 7: "máximo tamaño por burst").
    pub max_order_amount: Decimal,
}

impl Default for TradingConfig {
    fn default() -> Self {
        Self {
            environment: "mock".to_string(),
            taker_fee_rate: dec!(0.001),
            // 0.005 = 0.5% (consistente con Config::new: un umbral de 0.0001
            // no cubre ni la fee de una pata y aprobaría ráfagas pérdida).
            min_profit_threshold: dec!(0.005),
            initial_capital: dec!(500.0),
            max_drawdown_pct: dec!(0.03),
            cooldown_secs: 30,
            auto_burst_cooldown_secs: 5,
            ticker_max_age_ms: 5_000,
            max_slippage_tolerance: dec!(0.005),
            max_order_amount: dec!(1000.0),
        }
    }
}
