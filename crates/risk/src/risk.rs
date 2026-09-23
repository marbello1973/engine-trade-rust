use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use strategy::ArbitrageOpportunity;

/// Configuración de parámetros de gestión de riesgo.
#[derive(Debug, Clone)]
pub struct RiskConfig {
    /// Monto máximo permitido por operación (ej. 1000.0 USDT).
    pub max_order_amount: Decimal,
    /// Tolerancia máxima de deslizamiento/caída de beneficio (ej. 0.005 = 0.5%).
    pub max_slippage_tolerance: Decimal,
}

impl Default for RiskConfig {
    fn default() -> Self {
        Self {
            max_order_amount: dec!(1000.0),
            max_slippage_tolerance: dec!(0.005),
        }
    }
}

/// Representa el resultado explícito de la evaluación de riesgo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RiskDecision {
    Approved,
    Rejected {
        reason: String,
    },
}

/// Gestor defensivo de riesgo.
#[derive(Debug, Clone)]
pub struct Risk {
    config: RiskConfig,
}

impl Default for Risk {
    fn default() -> Self {
        Self::new(RiskConfig::default())
    }
}

impl Risk {
    pub fn new(config: RiskConfig) -> Self {
        Self { config }
    }
    pub fn config(&self) -> &RiskConfig {
        &self.config
    }

    /// Evalúa una oportunidad de arbitraje detectada por la estrategia.
    /// Devuelve `RiskDecision::Approved` si pasa todos los filtros,
    /// o `RiskDecision::Rejected` con la razón del rechazo.
    pub fn evaluate_opportunity(&self, opportunity: &ArbitrageOpportunity) -> RiskDecision {
        // Verificar el monto de la orden
        if opportunity.initial_amount > self.config.max_order_amount {
            return RiskDecision::Rejected {
                reason: format!(
                    "Monto inicial ({}) excede el límite máximo permitido ({})",
                    opportunity.initial_amount, self.config.max_order_amount
                ),
            };
        }

        // Regla 2: Validar que el beneficio neto siga siendo positivo
        if opportunity.net_profit <= Decimal::ZERO {
            return RiskDecision::Rejected {
                reason: format!(
                    "Beneficio neto {} no es positivo",
                    opportunity.net_profit
                ),
            };
        }
        // Si pasa todos los filtros, aprobar la oportunidad
        RiskDecision::Approved
    }
    
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use strategy::{ArbitrageOpportunity, ArbitragePath};
    use models::symbol::Symbol;

    fn create_opportunity(initial_amount: Decimal, net_profit: Decimal) -> ArbitrageOpportunity {
        ArbitrageOpportunity {
            path: ArbitragePath {
                leg1: Symbol::new("BTCUSDT").unwrap(),
                leg2: Symbol::new("ETHBTC").unwrap(),
                leg3: Symbol::new("ETHUSDT").unwrap(),
            },
            initial_amount,
            final_amount: initial_amount + net_profit,
            estimated_fees: dec!(0.0),
            net_profit,
            profit_percentage: net_profit / initial_amount,
        }
    }

    #[test]
    fn approves_safe_opportunity() {
        let risk = Risk::default();
        let opportunity = create_opportunity(dec!(500.0), dec!(10.0));
        let decision = risk.evaluate_opportunity(&opportunity);
        assert_eq!(decision, RiskDecision::Approved);
    }

    #[test]
    fn rejects_opportunity_exceeding_max_amount() {
        let risk = Risk::default();
        let opportunity = create_opportunity(dec!(1500.0), dec!(10.0));
        let decision = risk.evaluate_opportunity(&opportunity);
        assert_eq!(decision, RiskDecision::Rejected {
            reason: format!(
                "Monto inicial ({}) excede el límite máximo permitido ({})",
                opportunity.initial_amount, risk.config.max_order_amount
            ),
        }); 
    }

    #[test]
    fn rejects_opportunity_with_negative_profit() {
        let risk = Risk::default();
        let opportunity = create_opportunity(dec!(500.0), dec!(-5.0));
        let decision = risk.evaluate_opportunity(&opportunity);
        assert_eq!(decision, RiskDecision::Rejected {
            reason: format!(
                "Beneficio neto {} no es positivo",
                opportunity.net_profit
            ),
        });
    }


}