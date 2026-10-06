//! SEGUNDA ETAPA (§15, §17, §20): ranking de candidatos evaluados.
//!
//! - Orden principal: **NET PROFIT USDT** de mayor a menor (§15). Los
//!   `EXECUTABLE` siempre encabezan; después los rechazados que sí tienen
//!   neto calculado (diagnóstico útil) y al final los rechazados sin neto
//!   (p. ej. `UNSUPPORTED_DIRECTION`), con desempates deterministas.
//! - §17: el orden NO se hace por "moneda con menor comisión": se ordena por
//!   el resultado neto del ciclo completo (fees + spread + slippage + floors),
//!   que es lo que realmente importa.
//! - Contadores §20: descubiertos / evaluados / ejecutables / rechazos por
//!   razón ("principales rechazos").
//!
//! Lógica pura: no ejecuta órdenes (§21).

use rust_decimal::Decimal;

use crate::discovery::{DirectionStatus, TriangleCandidate};
use crate::evaluate::{EvalParams, OpportunityCandidate, OpportunityStatus, evaluate_candidate};
use crate::ticker::TickerStore;

/// Entrada rankeada (§15: incluye `rank` explícito).
#[derive(Debug, Clone, PartialEq)]
pub struct RankedOpportunity {
    /// Posición 1-based en el ranking.
    pub rank: usize,
    pub opp: OpportunityCandidate,
}

/// Resultado de una pasada de escaneo (§20: contadores + TOP + rechazos).
#[derive(Debug, Clone)]
pub struct ScanReport {
    /// Triángulos descubiertos (soportados + dirección inversa).
    pub discovered: usize,
    /// Candidatos evaluados con el motor (soportados; los inversos se
    /// rechazan por dirección sin consultar mercado).
    pub evaluated: usize,
    /// Candidatos con status EXECUTABLE.
    pub executable: usize,
    /// Resultados rechazados (incluye los `UNSUPPORTED_DIRECTION`).
    pub rejected: usize,
    /// TOP-N ya ordenado (§15) con `rank` asignado.
    pub ranked: Vec<RankedOpportunity>,
    /// Principales rechazos (§20): `(razón §14, conteo)` ordenado por
    /// frecuencia (desempate por código, para ser determinista).
    pub rejection_counts: Vec<(&'static str, usize)>,
}

/// Estado inicial (antes del primer escaneo o en modo Mock sin candidatos).
impl Default for ScanReport {
    fn default() -> Self {
        Self {
            discovered: 0,
            evaluated: 0,
            executable: 0,
            rejected: 0,
            ranked: Vec::new(),
            rejection_counts: Vec::new(),
        }
    }
}

/// Orden del ranking (§15/§17): ejecutables primero; dentro, mayor
/// `net_profit` primero; `None` va al final; desempates por razón y ruta.
fn cmp_candidates(a: &OpportunityCandidate, b: &OpportunityCandidate) -> std::cmp::Ordering {
    b.is_executable()
        .cmp(&a.is_executable())
        .then_with(|| {
            b.net_profit
                .unwrap_or(Decimal::MIN)
                .cmp(&a.net_profit.unwrap_or(Decimal::MIN))
        })
        .then_with(|| a.reason.cmp(&b.reason))
        .then_with(|| a.route.cmp(&b.route))
}

/// Ordena los resultados por NET PROFIT (§15) y les asigna `rank` 1-based.
pub fn rank_opportunities(mut results: Vec<OpportunityCandidate>) -> Vec<RankedOpportunity> {
    results.sort_by(cmp_candidates);
    results
        .into_iter()
        .enumerate()
        .map(|(i, opp)| RankedOpportunity { rank: i + 1, opp })
        .collect()
}

/// Escanea una lista de triángulos descubiertos: evalúa cada uno con el
/// motor existente (§REGLA FUNDAMENTAL) y devuelve contadores §20 + el
/// ranking §15 recortado a `top_n` (la TUI muestra TOP 5, §20).
/// Nunca ejecuta órdenes (§21).
pub fn scan(
    candidates: &[TriangleCandidate],
    tickers: &TickerStore,
    params: &EvalParams,
    top_n: usize,
) -> ScanReport {
    let results: Vec<OpportunityCandidate> = candidates
        .iter()
        .map(|c| evaluate_candidate(c, tickers, params))
        .collect();

    let executable = results
        .iter()
        .filter(|r| r.status == OpportunityStatus::Executable)
        .count();

    // Principales rechazos (§20): conteo por razón y orden por frecuencia.
    let mut counts: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::new();
    for r in results.iter().filter(|r| r.reason.is_some()) {
        *counts.entry(r.reason.unwrap()).or_insert(0) += 1;
    }
    let mut rejection_counts: Vec<(&'static str, usize)> = counts.into_iter().collect();
    rejection_counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    let ranked = rank_opportunities(results)
        .into_iter()
        .take(top_n)
        .collect();

    ScanReport {
        discovered: candidates.len(),
        evaluated: candidates
            .iter()
            .filter(|c| c.status == DirectionStatus::Supported)
            .count(),
        executable,
        rejected: rejection_counts.iter().map(|(_, n)| n).sum(),
        ranked,
        rejection_counts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::{DirectionStatus, TriangleCandidate};
    use crate::rules::SymbolFilter;
    use crate::ticker::MarketTicker;
    use rust_decimal_macros::dec;
    use std::collections::HashMap;

    const NOW: u64 = 1_000_000;
    const MAX_AGE: u64 = 5_000;
    const INITIAL: Decimal = dec!(13.93);
    const FEE: Decimal = dec!(0.00075);
    const THRESHOLD: Decimal = dec!(0.005);
    const TOL: Decimal = dec!(0.005);

    /// Candidato con símbolos propios por "tag" (cada uno con sus tickers).
    fn candidato(tag: &str, status: DirectionStatus) -> TriangleCandidate {
        TriangleCandidate {
            quote_asset: "USDT".to_string(),
            asset_a: format!("AA{tag}"),
            asset_b: format!("BB{tag}"),
            symbol_leg1: format!("AA{tag}USDT"),
            symbol_leg2: format!("BB{tag}AA{tag}"),
            symbol_leg3: format!("BB{tag}USDT"),
            status,
        }
    }

    /// Ticketers de un candidato: ask1/ask2 de compra y bid3 de venta, con
    /// un spread mínimo (~0.1%) y profundidad holgada.
    fn add_tickers(
        store: &mut TickerStore,
        tag: &str,
        ask1: Decimal,
        ask2: Decimal,
        bid3: Decimal,
    ) {
        let legs = [
            (
                format!("AA{tag}USDT"),
                ask1 * dec!(0.999),
                ask1,
                dec!(1000.0),
                dec!(1000.0),
            ),
            (
                format!("BB{tag}AA{tag}"),
                ask2 * dec!(0.999),
                ask2,
                dec!(100000.0),
                dec!(100000.0),
            ),
            (
                format!("BB{tag}USDT"),
                bid3,
                bid3 * dec!(1.001),
                dec!(100000.0),
                dec!(100000.0),
            ),
        ];
        for (symbol, bid, ask, bid_qty, ask_qty) in legs {
            store.update(MarketTicker {
                symbol,
                bid_price: bid,
                bid_qty,
                ask_price: ask,
                ask_qty,
                received_at_ms: NOW,
            });
        }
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

    /// T12 (§19): múltiples triángulos → ranking correcto por NET PROFIT.
    ///
    /// 4 candidatos con los mismos filtros genéricos y 13.93 USDT:
    /// - B: bruto +5% → neto ≈ +0.664 → EXECUTABLE
    /// - A: bruto +3% → neto ≈ +0.386 → EXECUTABLE
    /// - C: bruto +1% → neto ≈ +0.108 (supera threshold) pero peor caso
    ///   slippage negativo → REJECTED (SLIPPAGE_TOO_HIGH)
    /// - D: dirección inversa → REJECTED (UNSUPPORTED_DIRECTION, sin neto)
    #[test]
    fn t12_ranking_orders_by_net_profit() {
        let mut store = TickerStore::default();
        let a = candidato("A", DirectionStatus::Supported);
        let b = candidato("B", DirectionStatus::Supported);
        let c = candidato("C", DirectionStatus::Supported);
        let d = candidato("D", DirectionStatus::UnsupportedDirection);
        add_tickers(&mut store, "A", dec!(0.55), dec!(0.02), dec!(0.01133));
        add_tickers(&mut store, "B", dec!(0.55), dec!(0.02), dec!(0.01155));
        add_tickers(&mut store, "C", dec!(0.55), dec!(0.02), dec!(0.01111));
        // D no necesita tickers (se rechaza por dirección).

        let filters = HashMap::new(); // defaults genéricos por símbolo
        let report = scan(&[a, b, c, d], &store, &params(&filters), 10);

        // Contadores §20
        assert_eq!(report.discovered, 4);
        assert_eq!(report.evaluated, 3); // 3 soportados (D no evalúa mercado)
        assert_eq!(report.executable, 2);
        assert_eq!(report.rejected, 2);

        // Orden por NET PROFIT USDT, ejecutables primero
        let order: Vec<&str> = report
            .ranked
            .iter()
            .map(|r| r.opp.asset_a.as_str())
            .collect();
        assert_eq!(order, vec!["AAB", "AAA", "AAC", "AAD"]);
        assert_eq!(report.ranked[0].rank, 1);
        assert_eq!(report.ranked[1].rank, 2);
        assert_eq!(report.ranked[2].rank, 3);
        assert_eq!(report.ranked[3].rank, 4);

        // Los dos primeros son EXECUTABLES con neto decreciente
        assert!(report.ranked[0].opp.is_executable());
        assert!(report.ranked[1].opp.is_executable());
        let net_b = report.ranked[0].opp.net_profit.unwrap();
        let net_a = report.ranked[1].opp.net_profit.unwrap();
        assert!(
            net_b > net_a && net_a > dec!(0.06965),
            "net_b={net_b} net_a={net_a}"
        );

        // C tiene neto positivo pero está rechazado por slippage
        assert!(!report.ranked[2].opp.is_executable());
        assert_eq!(
            report.ranked[2].opp.reason,
            Some(crate::evaluate::SLIPPAGE_TOO_HIGH)
        );
        assert!(report.ranked[2].opp.net_profit.unwrap() > Decimal::ZERO);

        // D al final: sin neto, rechazo por dirección
        assert_eq!(
            report.ranked[3].opp.reason,
            Some(crate::evaluate::UNSUPPORTED_DIRECTION)
        );
        assert!(report.ranked[3].opp.net_profit.is_none());

        // Principales rechazos (§20): frecuencia y desempate determinista
        assert_eq!(
            report.rejection_counts,
            vec![
                (crate::evaluate::SLIPPAGE_TOO_HIGH, 1),
                (crate::evaluate::UNSUPPORTED_DIRECTION, 1),
            ]
        );
    }

    /// §20: `top_n` recorta el TOP sin perder los contadores globales.
    #[test]
    fn top_n_truncates_but_counters_are_global() {
        let mut store = TickerStore::default();
        let mut candidatos = Vec::new();
        for (i, bid3) in [dec!(0.01155), dec!(0.01133), dec!(0.01111)]
            .into_iter()
            .enumerate()
        {
            let tag = format!("T{i}");
            candidatos.push(candidato(&tag, DirectionStatus::Supported));
            add_tickers(&mut store, &tag, dec!(0.55), dec!(0.02), bid3);
        }
        let filters = HashMap::new();
        let report = scan(&candidatos, &store, &params(&filters), 2);

        assert_eq!(report.ranked.len(), 2, "recorte a top_n");
        assert_eq!(report.discovered, 3, "contadores globales sin recortar");
        assert_eq!(report.executable, 2);
        assert_eq!(report.ranked[0].rank, 1);
        assert_eq!(report.ranked[1].rank, 2);
    }

    /// §15: ranking TOTAL ordenado estrictamente por neto entre ejecutables.
    #[test]
    fn executable_order_is_strictly_descending_by_net() {
        let mut store = TickerStore::default();
        let mut candidatos = Vec::new();
        for (i, bid3) in [dec!(0.01133), dec!(0.01181), dec!(0.01155)]
            .into_iter()
            .enumerate()
        {
            let tag = format!("S{i}");
            candidatos.push(candidato(&tag, DirectionStatus::Supported));
            add_tickers(&mut store, &tag, dec!(0.55), dec!(0.02), bid3);
        }
        let filters = HashMap::new();
        let report = scan(&candidatos, &store, &params(&filters), 10);

        let nets: Vec<Decimal> = report
            .ranked
            .iter()
            .filter(|r| r.opp.is_executable())
            .map(|r| r.opp.net_profit.unwrap())
            .collect();
        assert_eq!(nets.len(), 3, "los tres superan threshold y slippage");
        assert!(
            nets.windows(2).all(|w| w[0] >= w[1]),
            "orden descendente: {nets:?}"
        );
    }

    /// Paso 5: modo Mock (sin exchangeInfo → sin candidatos) → reporte vacío
    /// sin pánico. Es el camino que recorre la TUI en entorno sin REST.
    #[test]
    fn scan_sin_candidatos_devuelve_reporte_vacio() {
        let filters = HashMap::new();
        let report = scan(&[], &TickerStore::default(), &params(&filters), 5);

        assert_eq!(report.discovered, 0);
        assert_eq!(report.evaluated, 0);
        assert_eq!(report.executable, 0);
        assert_eq!(report.rejected, 0);
        assert!(report.ranked.is_empty());
        assert!(report.rejection_counts.is_empty());
    }

    /// §26 SIMULACIÓN FINAL con 13.93 USDT: escenario mixto (2 ejecutables +
    /// 4 rechazos con motivos distintos) con todos los campos de §26.
    /// Ejecutar con `cargo test -p domain simulacion -- --nocapture` para
    /// ver la tabla completa.
    #[test]
    fn simulacion_final_13_93_usdt() {
        let mut store = TickerStore::default();
        let mut candidatos = Vec::new();
        // A y B: rentables y ejecutables. C: pasa threshold pero no el peor
        // caso de slippage. D: liquidez insuficiente. E: minNotional > capital.
        let escenarios: [(&str, Decimal); 5] = [
            ("A", dec!(0.01155)), // +5% bruto → ejecutable
            ("B", dec!(0.01133)), // +3% bruto → ejecutable
            ("C", dec!(0.01111)), // +1% bruto → SLIPPAGE_TOO_HIGH
            ("D", dec!(0.01155)), // rentable pero askQty leg2 = 1
            ("E", dec!(0.01155)), // rentable pero minNotional 20 > 13.93
        ];
        for (tag, bid3) in escenarios {
            candidatos.push(candidato(tag, DirectionStatus::Supported));
            add_tickers(&mut store, tag, dec!(0.55), dec!(0.02), bid3);
        }
        // D: liquidez insuficiente en la pata 2 (askQty 1 « ~1265). El
        // símbolo se toma DEL propio candidato: nunca se concatena a mano.
        store.update(MarketTicker {
            symbol: candidatos[3].symbol_leg2.clone(),
            bid_price: dec!(0.01998),
            bid_qty: dec!(100000.0),
            ask_price: dec!(0.02),
            ask_qty: dec!(1.0),
            received_at_ms: NOW,
        });
        // E: minNotional 20 > 13.93 SOLO en SU leg1 (símbolos distintos por tag)
        let mut filters = HashMap::new();
        let mut f_e = SymbolFilter::default_for("AAEUSDT");
        f_e.min_notional = dec!(20.0);
        filters.insert("AAEUSDT".to_string(), f_e);
        // F: dirección inversa (sin tickers)
        candidatos.push(candidato("F", DirectionStatus::UnsupportedDirection));

        let report = scan(&candidatos, &store, &params(&filters), 5);

        // ── Contadores §26 ──
        assert_eq!(report.discovered, 6);
        assert_eq!(report.evaluated, 5);
        assert_eq!(report.executable, 2);
        assert_eq!(report.rejected, 4);

        // ── TOP: ejecutables primero, por NET PROFIT ──
        assert!(report.ranked[0].opp.is_executable());
        assert!(report.ranked[1].opp.is_executable());
        let o = &report.ranked[0].opp;
        assert_eq!(o.initial_amount, INITIAL);
        assert!(o.final_amount.unwrap() > INITIAL);
        assert!(o.net_profit.unwrap() > dec!(0.0));
        assert!(o.profit_percent.unwrap() >= THRESHOLD);
        assert!(o.total_fee_usdt.unwrap() > Decimal::ZERO);
        assert!(o.spread_total.unwrap() > Decimal::ZERO);
        assert_eq!(o.liquidity_ok, Some(true));
        assert!(o.worst_net_profit.unwrap() >= Decimal::ZERO); // slippage OK

        // Rechazos del TOP con sus razones §14
        assert_eq!(
            report.ranked[2].opp.reason,
            Some(crate::evaluate::SLIPPAGE_TOO_HIGH)
        );
        assert_eq!(
            report.ranked[3].opp.reason,
            Some(crate::evaluate::INSUFFICIENT_LIQUIDITY)
        );
        assert_eq!(
            report.ranked[4].opp.reason,
            Some(crate::evaluate::MIN_NOTIONAL)
        );

        // El rechazo fuera del TOP sigue contándose en "Principales rechazos"
        let codes: Vec<&str> = report.rejection_counts.iter().map(|(c, _)| *c).collect();
        assert!(codes.contains(&crate::evaluate::UNSUPPORTED_DIRECTION));

        // ── Tabla §26 (visible con --nocapture) ──
        println!("\n=== SIMULACIÓN FINAL §26 — capital 13.93 USDT (hermética, sin Binance) ===");
        println!(
            "Descubiertos: {} | Evaluados: {} | Rechazados: {} | Ejecutables: {}",
            report.discovered, report.evaluated, report.rejected, report.executable
        );
        println!(
            "Principales rechazos: {}",
            report
                .rejection_counts
                .iter()
                .map(|(c, n)| format!("{c} ({n})"))
                .collect::<Vec<_>>()
                .join(" · ")
        );
        for e in &report.ranked {
            let o = &e.opp;
            println!(
                "\n#{} {} | símbolos: {} / {} / {}",
                e.rank, o.route, o.symbol_leg1, o.symbol_leg2, o.symbol_leg3
            );
            println!(
                "  Inicial: {:.6} USDT | Final: {}",
                o.initial_amount,
                o.final_amount
                    .map(|f| format!("{:.6} USDT", f))
                    .unwrap_or_else(|| "—".to_string())
            );
            println!(
                "  Net: {} | Net %: {}",
                o.net_profit
                    .map(|n| format!("{:+.6} USDT", n))
                    .unwrap_or_else(|| "—".to_string()),
                o.profit_percent
                    .map(|p| format!("{:+.3}%", p * dec!(100.0)))
                    .unwrap_or_else(|| "—".to_string())
            );
            println!(
                "  Fees: {} | Spread: {}",
                o.total_fee_usdt
                    .map(|f| format!("{:.6} USDT", f))
                    .unwrap_or_else(|| "—".to_string()),
                o.spread_total
                    .map(|s| format!("{:.4}%", s * dec!(100.0)))
                    .unwrap_or_else(|| "—".to_string())
            );
            println!(
                "  Liquidez: {} | Slippage (peor caso 0.5%×3): {}",
                match o.liquidity_ok {
                    Some(true) => "OK".to_string(),
                    Some(false) => "INSUFICIENTE".to_string(),
                    None => "—".to_string(),
                },
                o.worst_net_profit
                    .map(|w| format!("{:+.6} USDT", w))
                    .unwrap_or_else(|| "NO EVALUADO".to_string())
            );
            println!(
                "  Status: {}",
                match o.status {
                    OpportunityStatus::Executable => "EXECUTABLE".to_string(),
                    OpportunityStatus::Rejected => o.reason.unwrap_or("REJECTED").to_string(),
                }
            );
        }
        println!("\n(top_n = 5 por §20; el 6º candidato sigue en 'Principales rechazos')\n");
    }
}
