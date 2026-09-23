use models::symbol::Symbol;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;

/// Configuracion de parametros de la estrategia
#[derive(Debug, Clone)]
pub struct StrategyConfig {
    /// Umbral minimino de beneficio neto ejemplo 0.002 para 0.2%
    pub min_profit_threshold: Decimal,
    /// Tarifa por operacion taker ejemplo 0.001 para 0.1% 
    pub taker_fee_rate: Decimal,
}


impl Default for StrategyConfig {
    fn default() -> Self {
        Self {
            min_profit_threshold: dec!(0.002),  // 0.2%
            taker_fee_rate: dec!(0.001), // 0.1% por operacion
        }
    }
}

/// Representa la ruta de los 3 pares que componen el triangulo de arbitraje
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArbitragePath {
    pub leg1: Symbol,
    pub leg2: Symbol,
    pub leg3: Symbol,
}

/// Oportunidad de arbitraje detectada con desglose de beneficio y tarifas
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArbitrageOpportunity {
    pub path: ArbitragePath,
    pub initial_amount: Decimal,
    pub final_amount: Decimal,
    pub estimated_fees: Decimal,
    pub net_profit: Decimal,
    pub profit_percentage: Decimal,
}

/// Estructura principal de la estrategia de arbitraje triangular
#[derive(Debug, Clone)]
pub struct Strategy {
    pub config: StrategyConfig,
}

impl Default for Strategy {
    fn default() -> Self {
        Self::new(StrategyConfig::default())
    }
}

impl Strategy {
    pub fn new(config: StrategyConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &StrategyConfig {
        &self.config
    }

    /// Evalúa un ciclo de 3 pasos para detectar si existe beneficio neto real. 
    /// 
    /// 
    /// - \`rate1\`: Tasa del Paso 1 (ej. USDT -&gt; BTC)
    /// - \`rate2\`: Tasa del Paso 2 (ej. BTC -&gt; ETH) 
    /// - \`rate3\`: Tasa del Paso 3 (ej. ETH -&gt; USDT)
    pub fn evaluate_triangular_cycle(
        &self,
        path: ArbitragePath,
        initial_amount: Decimal,
        rate1: Decimal,
        rate2: Decimal,
        rate3: Decimal,
    ) -> Option<ArbitrageOpportunity> {
        if initial_amount <= Decimal::ZERO
            || rate1 <= Decimal::ZERO
            || rate2 <= Decimal::ZERO
            || rate3 <= Decimal::ZERO
        {
            return None;
        }

        let fee_factor = Decimal::ONE - self.config.taker_fee_rate;
        // Paso 1 Moneda A -> Moneda B (aplicando tarifa)
        let amount_after_leg1 = (initial_amount * rate1) * fee_factor;
        // Paso 2 Moneda B -> Moneda C (aplicando tarifa)
        let amount_after_leg2 = (amount_after_leg1 * rate2) * fee_factor;
        // Paso 3 Moneda C -> Moneda A (aplicando tarifa)
        let final_amount = (amount_after_leg2 * rate3) * fee_factor;

        // Calcular beneficio neto real
        let net_profit = final_amount - initial_amount;
        let profit_percentage = net_profit / initial_amount;
        
        // Oportunidad si supera el umbral configurado
        if net_profit >= self.config.min_profit_threshold {
            let gross_without_fees = initial_amount * rate1 * rate2 * rate3;
            let estimated_fees = gross_without_fees - final_amount;
            Some(ArbitrageOpportunity {
                path,
                initial_amount: initial_amount,
                final_amount,
                estimated_fees,
                net_profit,
                profit_percentage,
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn create_test_path() -> ArbitragePath {
        ArbitragePath {
            leg1: Symbol::new("BTCUSDT").unwrap(),
            leg2: Symbol::new("ETHBTC").unwrap(),
            leg3: Symbol::new("ETHUSDT").unwrap(),
        }
    }

    #[test]
    fn detects_profitable_opportunity(){
        let strategy = Strategy::default();
        let path = create_test_path();
        let initial = dec!(1000.0);
        let rate1 = dec!(0.02); 
        let rate2 = dec!(15.0);      
        let rate3 = dec!(35.0);      

        let result = strategy.evaluate_triangular_cycle(path, initial, rate1, rate2, rate3);
        assert!(result.is_some());
        let opp = result.unwrap();
        assert!(opp.net_profit > Decimal::ZERO);
        assert!(opp.profit_percentage >= strategy.config.min_profit_threshold);
    }

    #[test]
    fn rejects_unprofitable_cycle_due_to_fees(){
        let strategy = Strategy::default();
        let path = create_test_path();
        let initial = dec!(1000.0);
        let rate1 = dec!(1.0); 
        let rate2 = dec!(1.0);      
        let rate3 = dec!(1.001);      

        let result = strategy.evaluate_triangular_cycle(path, initial, rate1, rate2, rate3);
        assert!(result.is_none());
    }
}