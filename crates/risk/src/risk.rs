use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use strategy::ArbitrageOpportunity;

/// Configuración de parámetros de gestión de riesgo.
#[derive(Debug, Clone)]
pub struct RiskConfig {
    /// Monto máximo permitido por operación (ej. 1000.0 USDT).
    pub max_order_amount: Decimal,
    /// Tolerancia máxima de deslizamiento/caída de beneficio (ej. 0.005 = 0.5%).
    /// A-1: ya no es decorativa — `burst::check_fill_slippage` la compara contra
    /// el precio medio real de cada fill y aborta/rollback si la supera.
    pub max_slippage_tolerance: Decimal,
    /// Máximo Drawdown acumulado permitido antes de activar el Circuit Breaker (ej. 0.03 = 3.0%).
    pub max_drawdown_pct: Decimal,
    /// Duración del cooldown tras un rollback de emergencia (en segundos).
    pub cooldown_duration_secs: u64,
    /// Cooldown entre ráfagas automáticas consecutivas (en segundos).
    pub auto_burst_cooldown_secs: u64,
}

impl Default for RiskConfig {
    fn default() -> Self {
        Self {
            max_order_amount: dec!(1000.0),
            max_slippage_tolerance: dec!(0.005),
            max_drawdown_pct: dec!(0.03),
            cooldown_duration_secs: 30,
            auto_burst_cooldown_secs: 5,
        }
    }
}

/// Representa el resultado explícito de la evaluación de riesgo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RiskDecision {
    Approved,
    Rejected { reason: String },
    InCooldown { remaining_secs: u64 },
    CircuitBreakerTriggered { drawdown_pct: Decimal },
}

/// Gestor defensivo de riesgo (Combina filtros por Oportunidad + Protección de Sesión).
#[derive(Debug, Clone)]
pub struct Risk {
    pub config: RiskConfig,
    pub session_start_capital: Decimal,
    pub peak_capital: Decimal,
    pub max_drawdown_pct: Decimal,
    pub circuit_breaker_triggered: bool,
    pub cooldown_duration_secs: u64,
    pub auto_burst_cooldown_secs: u64,
    pub last_rollback_timestamp_ms: u64,
    pub last_auto_burst_timestamp_ms: u64,
}

/// Alias de tipo para garantizar 100% de compatibilidad con código legacy o referencias a RiskManager
pub type RiskManager = Risk;

impl Default for Risk {
    fn default() -> Self {
        Self::new(RiskConfig::default(), dec!(13.93))
    }
}

impl Risk {
    pub fn new(config: RiskConfig, initial_capital: Decimal) -> Self {
        let max_dd = config.max_drawdown_pct;
        let cd_secs = config.cooldown_duration_secs;
        let auto_cd_secs = config.auto_burst_cooldown_secs;
        Self {
            config,
            session_start_capital: initial_capital,
            peak_capital: initial_capital,
            max_drawdown_pct: max_dd,
            circuit_breaker_triggered: false,
            cooldown_duration_secs: cd_secs,
            auto_burst_cooldown_secs: auto_cd_secs,
            last_rollback_timestamp_ms: 0,
            last_auto_burst_timestamp_ms: 0,
        }
    }

    pub fn config(&self) -> &RiskConfig {
        &self.config
    }

    /// Obtiene el timestamp actual en milisegundos Unix (fuente única: `common::time`)
    pub fn get_timestamp_ms() -> u64 {
        common::time::now_ms()
    }

    /// Evalúa una oportunidad de arbitraje detectada por la estrategia.
    /// Devuelve `RiskDecision::Approved` si pasa todos los filtros,
    /// o `RiskDecision::Rejected` / `InCooldown` / `CircuitBreakerTriggered`.
    pub fn evaluate_opportunity(&self, opportunity: &ArbitrageOpportunity) -> RiskDecision {
        if self.circuit_breaker_triggered {
            return RiskDecision::CircuitBreakerTriggered {
                drawdown_pct: self.current_drawdown(opportunity.initial_amount),
            };
        }

        let (in_cooldown, remaining) = self.is_in_cooldown();
        if in_cooldown {
            return RiskDecision::InCooldown {
                remaining_secs: remaining,
            };
        }

        if opportunity.initial_amount > self.config.max_order_amount {
            return RiskDecision::Rejected {
                reason: format!(
                    "Monto inicial ({}) excede el límite máximo permitido ({})",
                    opportunity.initial_amount, self.config.max_order_amount
                ),
            };
        }

        if opportunity.net_profit <= Decimal::ZERO {
            return RiskDecision::Rejected {
                reason: format!("Beneficio neto {} no es positivo", opportunity.net_profit),
            };
        }

        RiskDecision::Approved
    }

    pub fn current_drawdown(&self, current_capital: Decimal) -> Decimal {
        if self.peak_capital > Decimal::ZERO {
            ((self.peak_capital - current_capital) / self.peak_capital) * dec!(100.0)
        } else {
            Decimal::ZERO
        }
    }

    pub fn is_in_cooldown(&self) -> (bool, u64) {
        let now = Self::get_timestamp_ms();

        if self.last_rollback_timestamp_ms > 0 {
            let elapsed_secs = (now.saturating_sub(self.last_rollback_timestamp_ms)) / 1000;
            if elapsed_secs < self.cooldown_duration_secs {
                let remaining = self.cooldown_duration_secs - elapsed_secs;
                return (true, remaining);
            }
        }

        if self.last_auto_burst_timestamp_ms > 0 {
            let elapsed_secs = (now.saturating_sub(self.last_auto_burst_timestamp_ms)) / 1000;
            if elapsed_secs < self.auto_burst_cooldown_secs {
                let remaining = self.auto_burst_cooldown_secs - elapsed_secs;
                return (true, remaining);
            }
        }

        (false, 0)
    }

    pub fn check_circuit_breaker(&mut self, current_capital: Decimal) -> Option<Decimal> {
        if current_capital > self.peak_capital {
            self.peak_capital = current_capital;
        }

        if self.peak_capital > dec!(0.0) {
            let drawdown = (self.peak_capital - current_capital) / self.peak_capital;
            if drawdown >= self.max_drawdown_pct && !self.circuit_breaker_triggered {
                self.circuit_breaker_triggered = true;
                return Some(drawdown * dec!(100.0));
            }
        }
        None
    }

    pub fn reset_circuit_breaker(&mut self, current_capital: Decimal) {
        self.circuit_breaker_triggered = false;
        self.session_start_capital = current_capital;
        self.peak_capital = current_capital;
    }

    pub fn record_rollback(&mut self) {
        self.last_rollback_timestamp_ms = Self::get_timestamp_ms();
    }

    pub fn record_auto_burst(&mut self) {
        self.last_auto_burst_timestamp_ms = Self::get_timestamp_ms();
    }
}

#[cfg(test)]
mod tests {
    use super::{Risk, RiskConfig};
    use rust_decimal_macros::dec;

    /// PASO 10 (ítem 15): circuit breaker — dispara EXACTAMENTE en el
    /// drawdown máximo (≥3%) con capital de 13.93 USDT, no dispara por
    /// debajo del umbral, no se re-dispara y el reset limpia el flag.
    #[test]
    fn circuit_breaker_trips_at_max_drawdown() {
        let mut risk = Risk::new(RiskConfig::default(), dec!(13.93)); // DD máx 3%

        // 13.93 → 13.51 = -3.01% ≥ 3% → dispara y devuelve el drawdown (%)
        let dd = risk.check_circuit_breaker(dec!(13.51));
        assert!(dd.is_some(), "dd = 3.01% ≥ 3% debe disparar");
        assert!(risk.circuit_breaker_triggered);

        // ya disparado → no se re-dispara (sigue activo, sin nuevo evento)
        assert!(risk.check_circuit_breaker(dec!(13.40)).is_none());
        assert!(risk.circuit_breaker_triggered);

        // reset → desactiva y re-sembrar la base en el capital indicado
        risk.reset_circuit_breaker(dec!(13.51));
        assert!(!risk.circuit_breaker_triggered);
        assert_eq!(risk.peak_capital, dec!(13.51));
    }

    /// PASO 10 (ítem 15): pérdidas por debajo del umbral (y subidas de
    /// capital) NO activan el breaker.
    #[test]
    fn circuit_breaker_stays_off_below_threshold() {
        let mut risk = Risk::new(RiskConfig::default(), dec!(13.93));
        // 13.93 → 13.60 = -2.37% < 3% → nada
        assert!(risk.check_circuit_breaker(dec!(13.60)).is_none());
        assert!(!risk.circuit_breaker_triggered);
        // capital al alza → sube el pico, tampoco dispara
        assert!(risk.check_circuit_breaker(dec!(14.50)).is_none());
        assert_eq!(risk.peak_capital, dec!(14.50));
    }

    /// PASO 10 (ítem 16): cooldown — recién creado NO está en cooldown;
    /// tras un rollback SÍ (30s por defecto, resto siempre ≥1 mientras
    /// active); y tras una ráfaga automática también (debounce de 5s).
    #[test]
    fn cooldown_active_after_rollback_and_auto_burst() {
        let mut risk = Risk::new(RiskConfig::default(), dec!(13.93));
        assert_eq!(risk.is_in_cooldown(), (false, 0), "sin cooldown inicial");

        risk.record_rollback();
        let (in_cd, remaining) = risk.is_in_cooldown();
        assert!(in_cd, "rollback → cooldown activo");
        assert!(
            (1..=30).contains(&remaining),
            "resto del cooldown: {remaining}"
        );

        // fuera del cooldown de rollback → manda el debounce de ráfaga auto
        risk.last_rollback_timestamp_ms = 0;
        risk.record_auto_burst();
        let (in_cd, remaining) = risk.is_in_cooldown();
        assert!(in_cd, "ráfaga auto → cooldown activo");
        assert!(
            (1..=5).contains(&remaining),
            "resto del debounce: {remaining}"
        );
    }

    /// PASO 10 (ítem 14): doble trigger — un segundo disparo automático
    /// inmediato queda DEBOUNCED por el cooldown (el flag se actualiza pero
    /// la ventana sigue activa con su resto).
    #[test]
    fn double_auto_trigger_is_debounced() {
        let mut risk = Risk::new(RiskConfig::default(), dec!(13.93));
        risk.record_auto_burst();
        assert!(risk.is_in_cooldown().0, "1er trigger → cooldown");

        risk.record_auto_burst(); // segundo trigger inmediato
        let (in_cd, remaining) = risk.is_in_cooldown();
        assert!(in_cd, "doble trigger bloqueado por cooldown");
        assert!(
            (1..=5).contains(&remaining),
            "resto tras doble trigger: {remaining}"
        );
    }
}
