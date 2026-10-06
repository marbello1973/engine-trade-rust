use rust_decimal::Decimal;
use rust_decimal_macros::dec;

/// La ruta del triángulo es un concepto de dominio: se re-exporta desde `domain`
/// para mantener compatibilidad con `strategy::strategy::ArbitragePath`.
pub use domain::path::ArbitragePath;

/// Configuracion de parametros de la estrategia
#[derive(Debug, Clone)]
pub struct StrategyConfig {
    /// Umbral mínimo de beneficio neto como **ratio sobre el capital inicial**
    /// (ej. 0.005 = 0.5% neto ya descontadas las 3 comisiones taker).
    /// Se compara contra `profit_percentage`, nunca contra el beneficio absoluto.
    pub min_profit_threshold: Decimal,
    /// Tarifa por operacion taker ejemplo 0.001 para 0.1%
    pub taker_fee_rate: Decimal,
}

impl Default for StrategyConfig {
    fn default() -> Self {
        Self {
            min_profit_threshold: dec!(0.005), // 0.5% neto (cubre el slippage real ≈0.3%)
            taker_fee_rate: dec!(0.001),       // 0.1% por operacion
        }
    }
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

        let fee_factor = domain::cycle::fee_factor(self.config.taker_fee_rate);
        // Paso 1 Moneda A -> Moneda B (aplicando tarifa)
        let amount_after_leg1 = (initial_amount * rate1) * fee_factor;
        // Paso 2 Moneda B -> Moneda C (aplicando tarifa)
        let amount_after_leg2 = (amount_after_leg1 * rate2) * fee_factor;
        // Paso 3 Moneda C -> Moneda A (aplicando tarifa)
        let final_amount = (amount_after_leg2 * rate3) * fee_factor;

        // Calcular beneficio neto real
        let net_profit = final_amount - initial_amount;
        let profit_percentage = net_profit / initial_amount;

        // Oportunidad si el beneficio PORCENTUAL supera el umbral configurado
        // (antes se comparaba el absoluto en USDT contra el ratio: bug de unidades
        //  que dejaba pasar oportunidades con margen real ≈ 0)
        if profit_percentage >= self.config.min_profit_threshold {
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
    use models::symbol::Symbol;
    use rust_decimal_macros::dec;

    fn create_test_path() -> ArbitragePath {
        ArbitragePath {
            leg1: Symbol::new("BTCUSDT").unwrap(),
            leg2: Symbol::new("ETHBTC").unwrap(),
            leg3: Symbol::new("ETHUSDT").unwrap(),
        }
    }

    #[test]
    fn detects_profitable_opportunity() {
        let strategy = Strategy::default();
        let path = create_test_path();
        let initial = dec!(13.93);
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
    fn rejects_unprofitable_cycle_due_to_fees() {
        let strategy = Strategy::default();
        let path = create_test_path();
        let initial = dec!(13.93);
        let rate1 = dec!(1.0);
        let rate2 = dec!(1.0);
        let rate3 = dec!(1.001);

        let result = strategy.evaluate_triangular_cycle(path, initial, rate1, rate2, rate3);
        assert!(result.is_none());
    }

    /// Regresión del bug de unidades: un net positivo en USDT (+0.99 de 1000)
    /// pero por debajo del umbral en % (0.099% < 0.5%) debe rechazarse.
    /// El gate antiguo comparaba `net_profit` absoluto contra el ratio y lo aceptaba.
    #[test]
    fn rejects_positive_profit_below_threshold() {
        let strategy = Strategy::default();
        let path = create_test_path();
        let initial = dec!(13.93);
        let rate1 = dec!(1.0);
        let rate2 = dec!(1.0);
        let rate3 = dec!(1.004);

        let result = strategy.evaluate_triangular_cycle(path, initial, rate1, rate2, rate3);
        assert!(
            result.is_none(),
            "ciclo con 0.099% neto no debe pasar un umbral de 0.5%"
        );
    }

    /// T6 (§18): beneficio neto EXACTAMENTE igual al umbral → **acepta** (`>=`),
    /// coherente con el gate ejecutable de `burst` (A-3). Comisión 0 para aislar
    /// la semántica del límite: 13.93 × 1.005 = 13.99965 → 0.06965 / 13.93 = 0.005.
    #[test]
    fn accepts_profit_exactly_at_threshold() {
        let strategy = Strategy::new(StrategyConfig {
            min_profit_threshold: dec!(0.005),
            taker_fee_rate: Decimal::ZERO,
        });
        let path = create_test_path();

        let result = strategy.evaluate_triangular_cycle(
            path,
            dec!(13.93),
            dec!(1.0),
            dec!(1.0),
            dec!(1.005),
        );
        let opp = result.expect("profit exactamente en el umbral debe aceptarse");
        assert_eq!(opp.profit_percentage, dec!(0.005));
    }

    /// T7 (§18): beneficio neto por debajo del umbral → **rechaza**.
    /// 13.93 × 1.0049 → 0.068257 / 13.93 = 0.0049 < 0.005.
    #[test]
    fn rejects_profit_below_threshold() {
        let strategy = Strategy::new(StrategyConfig {
            min_profit_threshold: dec!(0.005),
            taker_fee_rate: Decimal::ZERO,
        });
        let path = create_test_path();

        let result = strategy.evaluate_triangular_cycle(
            path,
            dec!(13.93),
            dec!(1.0),
            dec!(1.0),
            dec!(1.0049),
        );
        assert!(result.is_none(), "0.0049 < 0.005 debe rechazar");
    }

    /// T1 (§18): triángulo rentable con el capital real de 13.93 USDT →
    /// beneficio neto positivo. Rates 0.00001 / 50 / 2020 (bruto +1%) con
    /// fee 0.00075 aplicada pata a pata (ff³ = 0.99925³).
    /// Cálculo exacto pata a pata:
    /// 13.93 →0.0001393 → ×0.99925 = 0.000139195525
    /// → ×50 = 0.00695977625 → ×0.99925 = 0.0069545564178125
    /// → ×2020 = 14.04820396398125 → ×0.99925 = 14.0376678110082640625.
    #[test]
    fn t1_profitable_triangle_at_13_93_yields_positive_net_profit() {
        let strategy = Strategy::new(StrategyConfig {
            min_profit_threshold: dec!(0.005),
            taker_fee_rate: dec!(0.00075),
        });
        let path = create_test_path();
        let rate1 = dec!(0.00001); // BTC por USDT (BTC ≈ 100,000 USDT)
        let rate2 = dec!(50.0); // ETH por BTC (ETH ≈ 0.02 BTC)
        let rate3 = dec!(2020.0); // USDT por ETH (+1% de ineficiencia)

        let opp = strategy
            .evaluate_triangular_cycle(path, dec!(13.93), rate1, rate2, rate3)
            .expect("triángulo rentable a 13.93 debe detectarse");

        let gross = dec!(13.93) * rate1 * rate2 * rate3;
        assert_eq!(gross, dec!(14.0693)); // bruto exacto: +1%
        assert_eq!(opp.final_amount, dec!(14.0376678110082640625));
        assert_eq!(opp.net_profit, dec!(0.1076678110082640625));
        assert_eq!(opp.estimated_fees, gross - opp.final_amount); // ≈0.0316 USDT
        assert!(opp.final_amount > dec!(13.93));
        assert!(opp.profit_percentage >= dec!(0.005));
    }

    /// T2 (§18): triángulo NO rentable a 13.93 → `None`. Rates
    /// 0.00001 / 50 / 1960 → bruto 13.6514 (−2%): ya pierde SIN fees,
    /// así que el rechazo no depende ni del umbral.
    #[test]
    fn t2_unprofitable_triangle_at_13_93_returns_none() {
        let strategy = Strategy::new(StrategyConfig {
            min_profit_threshold: dec!(0.005),
            taker_fee_rate: dec!(0.00075),
        });
        let path = create_test_path();
        let rate1 = dec!(0.00001);
        let rate2 = dec!(50.0);
        let rate3 = dec!(1960.0);

        let result = strategy.evaluate_triangular_cycle(path, dec!(13.93), rate1, rate2, rate3);
        assert!(result.is_none(), "bruto 13.6514 < 13.93 debe devolver None");

        // Constatación: el bruto sin fees ya es pérdida.
        let gross = dec!(13.93) * rate1 * rate2 * rate3;
        assert_eq!(gross, dec!(13.6514));
        assert!(gross < dec!(13.93));
    }

    /// T8 (§18): la ruta INVERSA USDT → ETH → BTC → USDT se calcula
    /// CORRECTAMENTE cuando recibe las tasas con el lado de cada operación:
    /// op1 BUY ETH @ ask → 1/ask; op2 SELL ETH @ bid → bid directo;
    /// op3 SELL BTC @ bid → bid directo. La estrategia es agnóstica de
    /// dirección — lo que NO está soportado es GENERAR estas tasas
    /// (`engine.tick` usa patrón fijo compra/compra/venta) ni ejecutarlas
    /// (`burst` usa símbolos directos): ver `domain::path`.
    ///
    /// Cálculo exacto con fee 0.00075 (ff = 0.99925):
    /// 13.93 → ×0.0005 = 0.006965 → ×ff = 0.00695977625
    /// → ×0.05 = 0.0003479888125 → ×ff = 0.000347727820890625
    /// → ×41600 = 14.46547734905 → ×ff = 14.4546282410382125.
    #[test]
    fn t8_inverse_route_computed_with_sell_side_rates() {
        let strategy = Strategy::new(StrategyConfig {
            min_profit_threshold: dec!(0.005),
            taker_fee_rate: dec!(0.00075),
        });
        // Orden de la inversa: ETHUSDT, ETHBTC, BTCUSDT.
        let path = ArbitragePath {
            leg1: Symbol::new("ETHUSDT").unwrap(),
            leg2: Symbol::new("ETHBTC").unwrap(),
            leg3: Symbol::new("BTCUSDT").unwrap(),
        };
        let rate1 = dec!(0.0005); // 1 / ask(2000): BUY ETH con USDT
        let rate2 = dec!(0.05); // bid: SELL ETH → BTC (0.05 BTC/ETH)
        let rate3 = dec!(41600.0); // bid: SELL BTC → USDT

        let opp = strategy
            .evaluate_triangular_cycle(path, dec!(13.93), rate1, rate2, rate3)
            .expect("inversa con tasas de venta correctas debe calcularse");

        let gross = dec!(13.93) * rate1 * rate2 * rate3;
        assert_eq!(gross, dec!(14.4872)); // bruto exacto: +4%
        assert_eq!(opp.final_amount, dec!(14.4546282410382125));
        assert_eq!(opp.net_profit, dec!(0.5246282410382125));
        assert!(opp.final_amount > dec!(13.93));
        assert!(opp.profit_percentage >= dec!(0.005));
    }

    /// T8 (complemento): si se aplicara el patrón fijo de `engine.tick`
    /// (rate2 = 1/ask) a las MISMAS piernas de la inversa, la tasa 2 sería
    /// 1/0.05 = 20 en vez del bid 0.05 → un bruto FALSO de 5,794.88 USDT
    /// (×400 la realidad). Este es el motivo por el que la inversa está
    /// explícitamente NO soportada en vez de soportada a medias.
    #[test]
    fn t8_fixed_forward_pattern_on_inverse_legs_would_be_grossly_wrong() {
        let rate1 = dec!(0.0005); // correcto (op1 es compra)
        let rate2_fixed_pattern = dec!(1.0) / dec!(0.05); // 20 (WRONG: op2 es venta)
        let rate2_correct_bid = dec!(0.05);
        let rate3 = dec!(41600.0);

        let fake_gross = dec!(13.93) * rate1 * rate2_fixed_pattern * rate3;
        let real_gross = dec!(13.93) * rate1 * rate2_correct_bid * rate3;

        assert_eq!(fake_gross, dec!(5794.88));
        assert_eq!(real_gross, dec!(14.4872));
        assert_eq!(fake_gross / real_gross, dec!(400.0)); // ×400 de inflación
    }
}
