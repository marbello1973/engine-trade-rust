//! SEGUNDA ETAPA (§7-§14): evaluación de un triángulo candidato con el motor
//! de negocio ya corregido (REGLA FUNDAMENTAL: cero lógica paralela).
//!
//! Pipeline del gate final (§13), en orden:
//! 1. balance (capital > 0);
//! 2. dirección soportada (§4 → `UNSUPPORTED_DIRECTION`);
//! 3. símbolos válidos y distintos (`INVALID_SYMBOL`);
//! 4. ticker presente/válido/fresco (§6 → `NO_TICKER`/`INVALID_TICKER`/`STALE_TICKER`);
//! 5. sizing con filtros Binance + liquidez (§7/§8 → `MIN_NOTIONAL`,
//!    `INVALID_STEP_SIZE`, `MAX_QTY_EXCEEDED`, `INSUFFICIENT_LIQUIDITY`);
//! 6. profit ejecutable (§12 → `PROFIT_BELOW_THRESHOLD`);
//! 7. slippage dentro de `max_slippage_tolerance` (§11 → `SLIPPAGE_TOO_HIGH`).
//!
//! Reutiliza EXCLUSIVAMENTE:
//! - `crate::ticker::TickerStore::validated` (frescura/validez, §6);
//! - `crate::cycle::compute_cycle_sizes_for` (floor, filtros, liquidez, fee);
//! - `crate::cycle::executable_net_profit` (neto ejecutable, §12);
//! - `crate::cycle::fee_factor` (único sistema de fees, §9).
//!
//! Nunca ejecuta órdenes (§21): el resultado es solo un
//! [`OpportunityCandidate`] para evaluación y ranking.

use std::collections::HashMap;

use rust_decimal::Decimal;

use crate::cycle::{CycleError, CyclePrices, compute_cycle_sizes_for, executable_net_profit};
use crate::discovery::{DirectionStatus, TriangleCandidate};
use crate::rules::{FilterError, SymbolFilter};
use crate::ticker::TickerStore;

// ── Razones de rechazo (§14) ─────────────────────────────────────────────
// Las de nivel ticker se importan desde `crate::ticker` (fuente única).
pub use crate::ticker::{INVALID_TICKER, NO_TICKER, STALE_TICKER};

pub const INVALID_SYMBOL: &str = "INVALID_SYMBOL";
pub const INSUFFICIENT_LIQUIDITY: &str = "INSUFFICIENT_LIQUIDITY";
pub const INSUFFICIENT_BALANCE: &str = "INSUFFICIENT_BALANCE";
pub const MIN_NOTIONAL: &str = "MIN_NOTIONAL";
pub const INVALID_STEP_SIZE: &str = "INVALID_STEP_SIZE";
pub const MAX_QTY_EXCEEDED: &str = "MAX_QTY_EXCEEDED";
pub const INVALID_BID_ASK: &str = "INVALID_BID_ASK";
pub const SLIPPAGE_TOO_HIGH: &str = "SLIPPAGE_TOO_HIGH";
pub const PROFIT_BELOW_THRESHOLD: &str = "PROFIT_BELOW_THRESHOLD";
pub const UNSUPPORTED_DIRECTION: &str = "UNSUPPORTED_DIRECTION";

/// Estado final de un candidato (§13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpportunityStatus {
    /// Pasa los 15 puntos del gate: apto para mostrarse como ejecutable.
    Executable,
    /// Falló algún punto; `reason` indica cuál (§14).
    Rejected,
}

impl OpportunityStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            OpportunityStatus::Executable => "EXECUTABLE",
            OpportunityStatus::Rejected => "REJECTED",
        }
    }
}

/// Resultado de evaluar un triángulo candidato (§21: el resultado de esta
/// etapa es SOLO esta estructura; nunca una orden). Acumula los campos de
/// §15 para el ranking y la razón de rechazo cuando aplique.
#[derive(Debug, Clone, PartialEq)]
pub struct OpportunityCandidate {
    // ── Identidad (§15) ──
    pub route: String,
    pub quote_asset: String,
    pub asset_a: String,
    pub asset_b: String,
    pub symbol_leg1: String,
    pub symbol_leg2: String,
    pub symbol_leg3: String,
    // ── Decisión (§13/§14) ──
    pub status: OpportunityStatus,
    /// Código §14 si `status == Rejected`.
    pub reason: Option<&'static str>,
    /// Pata (1..=3) donde se detectó el fallo, cuando aplica.
    pub failed_leg: Option<u8>,
    // ── Dinero (§1, §12) ──
    pub initial_amount: Decimal,
    pub final_amount: Option<Decimal>,
    pub net_profit: Option<Decimal>,
    pub profit_percent: Option<Decimal>,
    /// Neto peor-caso con `max_slippage_tolerance` aplicado adverso en las
    /// 3 patas (§11): nunca se asume slippage = 0.
    pub worst_net_profit: Option<Decimal>,
    // ── Fees (§9): desglose de visualización en USDT ──
    pub fee_leg1_usdt: Option<Decimal>,
    pub fee_leg2_usdt: Option<Decimal>,
    pub fee_leg3_usdt: Option<Decimal>,
    pub total_fee_usdt: Option<Decimal>,
    // ── Spread (§10): (ask − bid) / bid por pata ──
    pub spread_leg1: Option<Decimal>,
    pub spread_leg2: Option<Decimal>,
    pub spread_leg3: Option<Decimal>,
    pub spread_total: Option<Decimal>,
    // ── Cantidades y liquidez (§7, §15) ──
    pub qty_leg1: Option<Decimal>,
    pub qty_leg2: Option<Decimal>,
    pub qty_leg3: Option<Decimal>,
    /// Liquidez de las 3 patas en su lado: `None` = aún no evaluada.
    pub liquidity_ok: Option<bool>,
}

impl OpportunityCandidate {
    fn from_candidate(candidate: &TriangleCandidate, initial_amount: Decimal) -> Self {
        Self {
            route: candidate.route(),
            quote_asset: candidate.quote_asset.clone(),
            asset_a: candidate.asset_a.clone(),
            asset_b: candidate.asset_b.clone(),
            symbol_leg1: candidate.symbol_leg1.clone(),
            symbol_leg2: candidate.symbol_leg2.clone(),
            symbol_leg3: candidate.symbol_leg3.clone(),
            status: OpportunityStatus::Rejected, // hasta que pase TODO el gate
            reason: None,
            failed_leg: None,
            initial_amount,
            final_amount: None,
            net_profit: None,
            profit_percent: None,
            worst_net_profit: None,
            fee_leg1_usdt: None,
            fee_leg2_usdt: None,
            fee_leg3_usdt: None,
            total_fee_usdt: None,
            spread_leg1: None,
            spread_leg2: None,
            spread_leg3: None,
            spread_total: None,
            qty_leg1: None,
            qty_leg2: None,
            qty_leg3: None,
            liquidity_ok: None,
        }
    }

    /// Marca REJECTED con razón §14 (conserva lo ya calculado para el
    /// diagnóstico de "principales rechazos", §20).
    fn reject(mut self, reason: &'static str, failed_leg: Option<u8>) -> Self {
        self.status = OpportunityStatus::Rejected;
        self.reason = Some(reason);
        self.failed_leg = failed_leg;
        self
    }

    pub fn is_executable(&self) -> bool {
        self.status == OpportunityStatus::Executable
    }
}

/// Parámetros de una pasada de evaluación (§1, §6, §9-§14).
pub struct EvalParams<'a> {
    /// §1: 13.93 USDT — capital fijo con el que se evalúan las oportunidades.
    pub initial_amount: Decimal,
    /// §9: única tarifa taker del sistema (`TRADING_TAKER_FEE_RATE`).
    pub taker_fee_rate: Decimal,
    /// §13/§14: umbral mínimo de beneficio neto como ratio (0.005 = 0.5%).
    pub min_profit_threshold: Decimal,
    /// §11: tolerancia máxima de slippage (0.005 = 0.5%) por pata.
    pub max_slippage_tolerance: Decimal,
    /// §6: frescura máxima del ticker en ms.
    pub ticker_max_age_ms: u64,
    /// Reloj inyectado (ms): los tests son herméticos (§19).
    pub now_ms: u64,
    /// Filtros Binance por símbolo (§8), p. ej. desde `App.symbol_filters`.
    pub filters: &'a HashMap<String, SymbolFilter>,
}

/// Evalúa un candidato contra los tickers del almacén y devuelve el
/// resultado con la razón de rechazo si no pasa el gate final (§13).
/// Nunca ejecuta órdenes (§21).
pub fn evaluate_candidate(
    candidate: &TriangleCandidate,
    tickers: &TickerStore,
    p: &EvalParams,
) -> OpportunityCandidate {
    let mut out = OpportunityCandidate::from_candidate(candidate, p.initial_amount);

    // 1. §13 balance: sin capital positivo no hay nada que evaluar.
    if p.initial_amount <= Decimal::ZERO {
        return out.reject(INSUFFICIENT_BALANCE, None);
    }

    // 2. §4 dirección: la ruta inversa NO es soportada y ni siquiera se
    //    consultan tickers (rechazo determinista, §14).
    if candidate.status == DirectionStatus::UnsupportedDirection {
        return out.reject(UNSUPPORTED_DIRECTION, None);
    }

    // 3. §13 símbolos: no vacíos y las 3 patas distintas.
    let legs = [
        candidate.symbol_leg1.as_str(),
        candidate.symbol_leg2.as_str(),
        candidate.symbol_leg3.as_str(),
    ];
    if legs.iter().any(|s| s.is_empty())
        || legs[0] == legs[1]
        || legs[1] == legs[2]
        || legs[0] == legs[2]
    {
        return out.reject(INVALID_SYMBOL, None);
    }

    // 4. §6 tickers: presentes, coherentes (ask ≥ bid, cantidades > 0) y frescos.
    let t1 = match tickers.validated(legs[0], p.now_ms, p.ticker_max_age_ms) {
        Ok(t) => t,
        Err(reason) => return out.reject(reason, Some(1)),
    };
    let t2 = match tickers.validated(legs[1], p.now_ms, p.ticker_max_age_ms) {
        Ok(t) => t,
        Err(reason) => return out.reject(reason, Some(2)),
    };
    let t3 = match tickers.validated(legs[2], p.now_ms, p.ticker_max_age_ms) {
        Ok(t) => t,
        Err(reason) => return out.reject(reason, Some(3)),
    };

    // §10 spread por pata: (ask − bid) / bid (bid > 0 garantizado arriba).
    let spread1 = (t1.ask_price - t1.bid_price) / t1.bid_price;
    let spread2 = (t2.ask_price - t2.bid_price) / t2.bid_price;
    let spread3 = (t3.ask_price - t3.bid_price) / t3.bid_price;
    out.spread_leg1 = Some(spread1);
    out.spread_leg2 = Some(spread2);
    out.spread_leg3 = Some(spread3);
    out.spread_total = Some(spread1 + spread2 + spread3);
    // Nota (§10): el spread NO es criterio de aprobación por sí solo; el
    // criterio final sigue siendo el NET PROFIT EJECUTABLE. Sin límite
    // MAX_SPREAD_PERCENT configurado, no se impone ninguno (no hardcodear).

    // §5 direcciones de precio: ASK en las compras, BID en la venta.
    let prices: CyclePrices = [t1.ask_price, t2.ask_price, t3.bid_price];
    // §7 liquidez en el lado de cada operación (askQty compras, bidQty venta).
    let depth = [t1.ask_qty, t2.ask_qty, t3.bid_qty];

    // 5. §7/§8 sizing: floor a stepSize, filtros y liquidez — motor existente.
    let sizes = match compute_cycle_sizes_for(
        p.initial_amount,
        prices,
        depth,
        p.taker_fee_rate,
        p.filters,
        legs,
    ) {
        Ok(s) => s,
        Err(e) => {
            let (reason, leg) = match e {
                CycleError::InvalidPrice => (INVALID_BID_ASK, None),
                CycleError::Filter { leg, error } => {
                    // Mapeo de motivos tipados a códigos §14:
                    // MinQty → INVALID_STEP_SIZE (tras el floor no se puede
                    // formar una cantidad válida con el step del símbolo).
                    let code = match error {
                        FilterError::MinQty => INVALID_STEP_SIZE,
                        FilterError::MaxQty => MAX_QTY_EXCEEDED,
                        FilterError::MinNotional => MIN_NOTIONAL,
                    };
                    (code, Some(leg))
                }
                CycleError::Liquidity { leg } => (INSUFFICIENT_LIQUIDITY, Some(leg)),
            };
            if matches!(e, CycleError::Liquidity { .. }) {
                out.liquidity_ok = Some(false);
            }
            return out.reject(reason, leg);
        }
    };
    out.liquidity_ok = Some(true);
    out.qty_leg1 = Some(sizes.qty_leg1);
    out.qty_leg2 = Some(sizes.qty_leg2);
    out.qty_leg3 = Some(sizes.qty_leg3);

    // 6. §12 profit ejecutable (cantidades flooreadas, neto de las 3 fees).
    let net = executable_net_profit(&sizes, &prices, p.taker_fee_rate);
    let percent = net / p.initial_amount;
    out.final_amount = Some(p.initial_amount + net);
    out.net_profit = Some(net);
    out.profit_percent = Some(percent);

    // §9 desglose de fees para mostrar (fee_rate × notional de cada pata
    // valorizado en USDT). El sistema de cálculo sigue siendo EXCLUSIVAMENTE
    // `fee_factor` pata a pata dentro de `compute_cycle_sizes_for`.
    let notional1_usdt = sizes.qty_leg1 * prices[0];
    let notional2_usdt = sizes.qty_leg2 * prices[1] * prices[0]; // B→A→USDT
    let notional3_usdt = sizes.qty_leg3 * prices[2];
    out.fee_leg1_usdt = Some(p.taker_fee_rate * notional1_usdt);
    out.fee_leg2_usdt = Some(p.taker_fee_rate * notional2_usdt);
    out.fee_leg3_usdt = Some(p.taker_fee_rate * notional3_usdt);
    out.total_fee_usdt =
        Some(p.taker_fee_rate * (notional1_usdt + notional2_usdt + notional3_usdt));

    // §13 threshold: se compara el profit NETO ejecutable (nunca el bruto).
    if percent < p.min_profit_threshold {
        return out.reject(PROFIT_BELOW_THRESHOLD, None);
    }

    // 7. §11 slippage: peor caso con `max_slippage_tolerance` adverso en las
    //    3 patas (compras más caras, venta más barata), re-evaluando con el
    //    MISMO motor. Si ni siquiera eso es seguro → RECHAZAR; no se asume
    //    slippage = 0.
    let tol = p.max_slippage_tolerance;
    let stressed_prices: CyclePrices = [
        prices[0] * (Decimal::ONE + tol),
        prices[1] * (Decimal::ONE + tol),
        prices[2] * (Decimal::ONE - tol),
    ];
    let worst = match compute_cycle_sizes_for(
        p.initial_amount,
        stressed_prices,
        depth,
        p.taker_fee_rate,
        p.filters,
        legs,
    ) {
        Ok(s) => executable_net_profit(&s, &stressed_prices, p.taker_fee_rate),
        // Con el peor precio permitido ya no es evaluable con seguridad.
        Err(_) => return out.reject(SLIPPAGE_TOO_HIGH, None),
    };
    out.worst_net_profit = Some(worst);
    if worst < Decimal::ZERO {
        return out.reject(SLIPPAGE_TOO_HIGH, None);
    }

    out.status = OpportunityStatus::Executable;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::{DirectionStatus, TriangleCandidate};
    use crate::ticker::{MarketTicker, TickerStore};
    use rust_decimal_macros::dec;

    const NOW: u64 = 1_000_000;
    const MAX_AGE: u64 = 5_000;
    const INITIAL: Decimal = dec!(13.93);
    const FEE: Decimal = dec!(0.00075);
    const THRESHOLD: Decimal = dec!(0.005);
    const TOL: Decimal = dec!(0.005);

    /// Candidato soportado genérico (patas canónicas para usar sus filtros default).
    fn candidato_soportado() -> TriangleCandidate {
        TriangleCandidate {
            quote_asset: "USDT".to_string(),
            asset_a: "BTC".to_string(),
            asset_b: "ETH".to_string(),
            symbol_leg1: "BTCUSDT".to_string(),
            symbol_leg2: "ETHBTC".to_string(),
            symbol_leg3: "ETHUSDT".to_string(),
            status: DirectionStatus::Supported,
        }
    }

    fn ticker(
        symbol: &str,
        bid: Decimal,
        ask: Decimal,
        bid_qty: Decimal,
        ask_qty: Decimal,
    ) -> MarketTicker {
        MarketTicker {
            symbol: symbol.to_string(),
            bid_price: bid,
            bid_qty,
            ask_price: ask,
            ask_qty,
            received_at_ms: NOW,
        }
    }

    fn filters_canonicos() -> HashMap<String, SymbolFilter> {
        let mut map = HashMap::new();
        for s in ["BTCUSDT", "ETHBTC", "ETHUSDT"] {
            map.insert(s.to_string(), SymbolFilter::default_for(s));
        }
        map
    }

    /// Escenario A: triángulo claramente rentable (~+3% bruto) con precios
    /// baratos para que el floor de stepSize no lo destruya.
    fn store_a() -> TickerStore {
        let mut store = TickerStore::default();
        store.update(ticker(
            "BTCUSDT",
            dec!(0.5495),
            dec!(0.55),
            dec!(500),
            dec!(1000),
        ));
        store.update(ticker(
            "ETHBTC",
            dec!(0.01999),
            dec!(0.02),
            dec!(5000),
            dec!(100000),
        ));
        store.update(ticker(
            "ETHUSDT",
            dec!(0.01133),
            dec!(0.01134),
            dec!(50000),
            dec!(100000),
        ));
        store
    }

    fn params<'a>(filters: &'a HashMap<String, SymbolFilter>) -> EvalParams<'a> {
        EvalParams {
            initial_amount: INITIAL,
            taker_fee_rate: FEE,
            min_profit_threshold: THRESHOLD,
            max_slippage_tolerance: TOL,
            ticker_max_age_ms: MAX_AGE,
            now_ms: NOW,
            filters,
        }
    }

    /// T6 (§19): liquidez insuficiente en una pata → rechazar con la razón.
    #[test]
    fn t6_insufficient_liquidity_rejected() {
        let mut store = store_a();
        // askQty ETHBTC (100) << qty2 necesaria (~1264)
        store.update(ticker(
            "ETHBTC",
            dec!(0.01999),
            dec!(0.02),
            dec!(5000),
            dec!(100),
        ));
        let filters = filters_canonicos();

        let out = evaluate_candidate(&candidato_soportado(), &store, &params(&filters));
        assert_eq!(out.status, OpportunityStatus::Rejected);
        assert_eq!(out.reason, Some(INSUFFICIENT_LIQUIDITY));
        assert_eq!(out.failed_leg, Some(2));
        assert_eq!(out.liquidity_ok, Some(false));
    }

    /// T7 (§19): beneficio TEÓRICO positivo (rate product > 1) pero el
    /// profit EJECUTABLE negativo por los floors → rechazar. Mismo patrón
    /// que el mercado real de la primera etapa (BTC caro + step fino).
    #[test]
    fn t7_theoretical_positive_but_executable_negative_rejected() {
        let mut store = TickerStore::default();
        store.update(ticker(
            "BTCUSDT",
            dec!(99999.99),
            dec!(100000.0),
            dec!(1),
            dec!(10),
        ));
        store.update(ticker(
            "ETHBTC",
            dec!(0.01999),
            dec!(0.02),
            dec!(100),
            dec!(100),
        ));
        store.update(ticker(
            "ETHUSDT",
            dec!(2020.0),
            dec!(2021.0),
            dec!(10),
            dec!(10),
        ));
        let filters = filters_canonicos();

        // Bruto teórico (sin floors ni fees): 13.93 × (1/100000) × (1/0.02) × 2020 = 14.0693 (+1%)
        let teorico =
            INITIAL * (dec!(1.0) / dec!(100000.0)) * (dec!(1.0) / dec!(0.02)) * dec!(2020.0);
        assert!(teorico > INITIAL, "el bruto teórico debe ser positivo");

        let out = evaluate_candidate(&candidato_soportado(), &store, &params(&filters));
        assert_eq!(out.status, OpportunityStatus::Rejected);
        assert_eq!(out.reason, Some(PROFIT_BELOW_THRESHOLD));
        let net = out.net_profit.expect("sizing completado");
        assert!(
            net < Decimal::ZERO,
            "el ejecutable tras floors (≈−1.21) debe ser NEGATIVO: {}",
            net
        );
    }

    /// T8 (§19): profit ejecutable > threshold (y peor-caso con slippage ≥ 0)
    /// → aceptar como EXECUTABLE.
    #[test]
    fn t8_executable_above_threshold_accepted() {
        let filters = filters_canonicos();
        let out = evaluate_candidate(&candidato_soportado(), &store_a(), &params(&filters));

        assert_eq!(
            out.status,
            OpportunityStatus::Executable,
            "reason={:?}",
            out.reason
        );
        assert!(out.reason.is_none());
        let net = out.net_profit.unwrap();
        let percent = out.profit_percent.unwrap();
        assert!(
            net > dec!(0.06965),
            "net {net} debe superar el 0.5% de 13.93"
        );
        assert!(percent >= THRESHOLD);
        assert!(
            out.worst_net_profit.unwrap() >= Decimal::ZERO,
            "slippage respetado"
        );
        // §15: campos básicos presentes
        assert!(out.final_amount.unwrap() > INITIAL);
        assert!(out.total_fee_usdt.unwrap() > Decimal::ZERO);
        assert_eq!(out.liquidity_ok, Some(true));
    }

    /// T9 (§19): MIN_NOTIONAL incumplido → rechazar con esa razón.
    #[test]
    fn t9_min_notional_rejected() {
        let mut filters = filters_canonicos();
        // minNotional de BTCUSDT por encima del capital disponible (20 > 13.93)
        filters.get_mut("BTCUSDT").unwrap().min_notional = dec!(20.0);

        let out = evaluate_candidate(&candidato_soportado(), &store_a(), &params(&filters));
        assert_eq!(out.status, OpportunityStatus::Rejected);
        assert_eq!(out.reason, Some(MIN_NOTIONAL));
        assert_eq!(out.failed_leg, Some(1));
    }

    /// T10 (§19): STEP_SIZE → la cantidad es el floor exacto al step del
    /// símbolo y NUNCA gasta de más (13.93/0.55 = 25.3272727… → 25.32727).
    #[test]
    fn t10_step_size_quantity_is_floored_exactly() {
        let filters = filters_canonicos();
        let out = evaluate_candidate(&candidato_soportado(), &store_a(), &params(&filters));

        assert_eq!(
            out.status,
            OpportunityStatus::Executable,
            "reason={:?}",
            out.reason
        );
        let qty1 = out.qty_leg1.unwrap();
        let step = SymbolFilter::default_for("BTCUSDT").step_size; // 0.00001
        assert_eq!(qty1, dec!(25.32727), "floor exacto al step");
        assert_eq!(
            (qty1 / step).fract(),
            Decimal::ZERO,
            "múltiplo exacto del step"
        );
        assert!(
            qty1 * dec!(0.55) <= INITIAL,
            "nunca se gasta más del capital: {}",
            qty1 * dec!(0.55)
        );
    }

    /// T11 (§19): dirección inversa → UNSUPPORTED_DIRECTION, y ni se piden
    /// tickers (rechazo determinista, §4).
    #[test]
    fn t11_unsupported_direction_rejected_without_tickers() {
        let mut candidato = candidato_soportado();
        candidato.status = DirectionStatus::UnsupportedDirection;
        let filters = filters_canonicos();

        let out = evaluate_candidate(&candidato, &TickerStore::default(), &params(&filters));
        assert_eq!(out.status, OpportunityStatus::Rejected);
        assert_eq!(out.reason, Some(UNSUPPORTED_DIRECTION));
    }

    /// §11: bruto ~+1% supera el threshold pero NO sobrevive al peor caso de
    /// `max_slippage_tolerance` en las 3 patas → SLIPPAGE_TOO_HIGH (nunca se
    /// asume slippage = 0).
    #[test]
    fn slippage_too_high_when_worst_case_loses_money() {
        let mut store = store_a();
        // Misma base que el escenario A pero con bid3 ≈ +1% en lugar de +3%
        // (13.93 × (1/0.55) × (1/0.02) × 0.01111 = 14.066… ≈ +1%).
        store.update(ticker(
            "ETHUSDT",
            dec!(0.01111),
            dec!(0.01112),
            dec!(50000),
            dec!(100000),
        ));
        let filters = filters_canonicos();

        let out = evaluate_candidate(&candidato_soportado(), &store, &params(&filters));
        // Paso el threshold…
        assert!(
            out.net_profit.unwrap() / INITIAL >= THRESHOLD,
            "el neto base debe superar el threshold: {:?}",
            out.net_profit
        );
        // …pero el peor caso con slippage es pérdida → rechazo.
        assert_eq!(out.status, OpportunityStatus::Rejected);
        assert_eq!(out.reason, Some(SLIPPAGE_TOO_HIGH));
        assert!(out.worst_net_profit.unwrap() < Decimal::ZERO);
    }

    /// §6/§14: ticker viejo → STALE_TICKER con la pata afectada.
    #[test]
    fn stale_ticker_rejected_with_leg() {
        let mut store = store_a();
        store.update(ticker(
            "BTCUSDT",
            dec!(0.5495),
            dec!(0.55),
            dec!(500),
            dec!(1000),
        ));
        // Reemplaza con uno recibido hace 10 s (> 5 s de frescura)
        let mut viejo = ticker("BTCUSDT", dec!(0.5495), dec!(0.55), dec!(500), dec!(1000));
        viejo.received_at_ms = NOW - 10_000;
        store.update(viejo);

        let filters = filters_canonicos();
        let out = evaluate_candidate(&candidato_soportado(), &store, &params(&filters));
        assert_eq!(out.reason, Some(STALE_TICKER));
        assert_eq!(out.failed_leg, Some(1));
    }

    /// §13 balance: capital no positivo → INSUFFICIENT_BALANCE.
    #[test]
    fn non_positive_balance_rejected() {
        let filters = filters_canonicos();
        let mut p = params(&filters);
        p.initial_amount = Decimal::ZERO;

        let out = evaluate_candidate(&candidato_soportado(), &store_a(), &p);
        assert_eq!(out.reason, Some(INSUFFICIENT_BALANCE));
    }

    /// §10: el spread por pata es (ask−bid)/bid y el total es la suma de los 3.
    #[test]
    fn spread_is_computed_per_leg_and_totalized() {
        let filters = filters_canonicos();
        let out = evaluate_candidate(&candidato_soportado(), &store_a(), &params(&filters));

        let s1 = out.spread_leg1.unwrap();
        let s2 = out.spread_leg2.unwrap();
        let s3 = out.spread_leg3.unwrap();
        let total = out.spread_total.unwrap();
        // (0.55 − 0.5495) / 0.5495 = 1/1099 ≈ 0.000909918
        assert!((s1 - dec!(0.000909918)).abs() < dec!(0.000001));
        assert!(s1 > Decimal::ZERO && s1 < dec!(0.01));
        assert!(s2 > Decimal::ZERO && s3 > Decimal::ZERO);
        assert_eq!(total, s1 + s2 + s3);
    }

    /// §9: desglose de fees por pata y total (fee_rate × notional en USDT).
    #[test]
    fn fee_breakdown_reported_per_leg() {
        let filters = filters_canonicos();
        let out = evaluate_candidate(&candidato_soportado(), &store_a(), &params(&filters));

        let f1 = out.fee_leg1_usdt.unwrap();
        let f2 = out.fee_leg2_usdt.unwrap();
        let f3 = out.fee_leg3_usdt.unwrap();
        assert!(f1 > Decimal::ZERO && f2 > Decimal::ZERO && f3 > Decimal::ZERO);
        assert_eq!(out.total_fee_usdt.unwrap(), f1 + f2 + f3);
        // Magnitud coherente: 0.075% de ~3 notionales de ~14 USDT → ≈0.03
        assert!(out.total_fee_usdt.unwrap() > dec!(0.01));
        assert!(out.total_fee_usdt.unwrap() < dec!(0.1));
    }
}
