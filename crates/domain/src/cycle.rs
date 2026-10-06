use std::collections::HashMap;

use rust_decimal::Decimal;
use rust_decimal_macros::dec;

use crate::rules::SymbolFilter;

/// Factor de comisión que sobrevive a cada pata (1 - taker_fee_rate).
/// Única fuente de verdad: strategy, engine y el cálculo de tamaños lo usan.
pub fn fee_factor(taker_fee_rate: Decimal) -> Decimal {
    Decimal::ONE - taker_fee_rate
}

/// Precios de las 3 patas del triángulo, en el orden:
/// `[pata1(ask), pata2(ask), pata3(bid)]` — asks para las patas de compra
/// y **bid** para la pata de venta (el notional de una venta se mide a precio
/// de venta). Ejemplo canónico: `[BTCUSDT(ask), ETHBTC(ask), ETHUSDT(bid)]`.
pub type CyclePrices = [Decimal; 3];

/// Liquidez disponible en el nivel superior del bookTicker para cada pata, en el
/// lado de la operación: `[BTCUSDT(askQty), ETHBTC(askQty), ETHUSDT(bidQty)]`.
/// Valor `0` = desconocida → el ciclo se rechaza (no se aprueba lo no comprobable).
pub type CycleDepth = [Decimal; 3];

/// Cantidades normalizadas (stepSize) y validadas (minQty/minNotional) de las 3 órdenes.
pub struct CycleSizes {
    /// Pata 1 (BTCUSDT): BTC comprado con USDT
    pub qty_leg1: Decimal,
    /// Pata 2 (ETHBTC): ETH comprado con el BTC neto de comisión
    pub qty_leg2: Decimal,
    /// Pata 3 (ETHUSDT): ETH vendido por USDT
    pub qty_leg3: Decimal,
}

/// Motivo de rechazo del sizing con la pata afectada (SEGUNDA ETAPA §14:
/// razones claras para el escáner, sin duplicar la lógica de validación).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CycleError {
    /// Alguna pata tiene precio no positivo.
    InvalidPrice,
    /// Filtro del símbolo incumplido (LOT_SIZE/MIN_NOTIONAL) en la pata `leg` (1..=3).
    Filter {
        leg: u8,
        error: crate::rules::FilterError,
    },
    /// La cantidad excede la liquidez del nivel superior (o es desconocida = 0).
    Liquidity { leg: u8 },
}

/// Calcula los tamaños de las 3 órdenes de una ráfaga triangular dado el capital,
/// los precios del triángulo (asks de compra + bid de venta), la liquidez del
/// nivel superior para cada lado, la comisión taker y los filtros de cada par.
///
/// Devuelve `None` si los precios no son válidos, si alguna pata incumple los
/// filtros del exchange (saldo/preciedad insuficientes) o si la cantidad pedida
/// supera la liquidez disponible en el libro (A-2: no se ejecuta lo que no cabe
/// en el nivel superior; una MARKET entraría caminando el libro y el fill real
/// se desviaría del precio esperado).
///
/// Equivalente a [`compute_cycle_sizes_for`] con los símbolos canónicos
/// (compatibilidad con los llamadores existentes de la primera etapa).
pub fn compute_cycle_sizes(
    initial_amount: Decimal,
    prices: CyclePrices,
    depth_qtys: CycleDepth,
    taker_fee_rate: Decimal,
    filters: &HashMap<String, SymbolFilter>,
) -> Option<CycleSizes> {
    compute_cycle_sizes_for(
        initial_amount,
        prices,
        depth_qtys,
        taker_fee_rate,
        filters,
        [crate::path::LEG1, crate::path::LEG2, crate::path::LEG3],
    )
    .ok()
}

/// Como [`compute_cycle_sizes`] pero con los **símbolos reales** de cada pata
/// (SEGUNDA ETAPA §REGLA FUNDAMENTAL: misma lógica, adaptación mínima para
/// evaluar cualquier triángulo descubierto, no solo el canónico) y con motivo
/// de rechazo tipado para registrar la razón (§14).
pub fn compute_cycle_sizes_for(
    initial_amount: Decimal,
    prices: CyclePrices,
    depth_qtys: CycleDepth,
    taker_fee_rate: Decimal,
    filters: &HashMap<String, SymbolFilter>,
    symbols: [&str; 3],
) -> Result<CycleSizes, CycleError> {
    let [price1, price2, price3] = prices;

    if price1 <= dec!(0.0) || price2 <= dec!(0.0) || price3 <= dec!(0.0) {
        return Err(CycleError::InvalidPrice);
    }

    let f1 = filter_for(filters, symbols[0]);
    let f2 = filter_for(filters, symbols[1]);
    let f3 = filter_for(filters, symbols[2]);

    // 1. Pata 1: BUY base1 con el quote (notional a ASK de la pata 1)
    let qty1_raw = initial_amount / price1;
    let qty_leg1 = f1.normalize_quantity(qty1_raw);
    if let Err(error) = f1.validate(qty_leg1, price1) {
        return Err(CycleError::Filter { leg: 1, error });
    }
    // A-2/§7: la compra no puede exceder el askQty disponible (0 = desconocido → rechazo)
    if qty_leg1 > depth_qtys[0] {
        return Err(CycleError::Liquidity { leg: 1 });
    }

    // 2. Pata 2: BUY base2 con base1 (neto de comisión de la pata 1, a ASK)
    let net_leg1 = qty_leg1 * fee_factor(taker_fee_rate);
    let qty2_raw = net_leg1 / price2;
    let qty_leg2 = f2.normalize_quantity(qty2_raw);
    if let Err(error) = f2.validate(qty_leg2, price2) {
        return Err(CycleError::Filter { leg: 2, error });
    }
    // A-2/§7: la compra no puede exceder el askQty disponible
    if qty_leg2 > depth_qtys[1] {
        return Err(CycleError::Liquidity { leg: 2 });
    }

    // 3. Pata 3: SELL base2 por el quote (neto de comisión de la pata 2, a BID)
    let net_leg2 = qty_leg2 * fee_factor(taker_fee_rate);
    let qty_leg3 = f3.normalize_quantity(net_leg2);
    if let Err(error) = f3.validate(qty_leg3, price3) {
        return Err(CycleError::Filter { leg: 3, error });
    }
    // A-2/§7: la venta no puede exceder el bidQty disponible
    if qty_leg3 > depth_qtys[2] {
        return Err(CycleError::Liquidity { leg: 3 });
    }

    Ok(CycleSizes {
        qty_leg1,
        qty_leg2,
        qty_leg3,
    })
}

/// PASO 3 (§LEG 2): cantidad de la pata 2 calculada EXCLUSIVAMENTE a partir
/// del activo REALMENTE recibido en la pata 1 (ejecutado menos su comisión
/// real, nunca la cantidad teórica del scanner ni la prevista antes del fill).
///
/// Aplica los filtros del par (floor a stepSize + minQty/maxQty/minNotional
/// validados al ASK de la pata 2) y la liquidez del nivel superior, con la
/// MISMA lógica que [`compute_cycle_sizes_for`] (fuente única de sizing).
///
/// Devuelve `Err(CycleError)` si no queda ninguna cantidad válida → la pata 2
/// no debe enviarse.
pub fn compute_leg2_from_received(
    received_base: Decimal,
    price2: Decimal,
    depth2: Decimal,
    filter_leg2: &SymbolFilter,
) -> Result<Decimal, CycleError> {
    if price2 <= dec!(0.0) {
        return Err(CycleError::InvalidPrice);
    }
    let qty2_raw = received_base / price2;
    let qty_leg2 = filter_leg2.normalize_quantity(qty2_raw);
    filter_leg2
        .validate(qty_leg2, price2)
        .map_err(|error| CycleError::Filter { leg: 2, error })?;
    if qty_leg2 > depth2 {
        return Err(CycleError::Liquidity { leg: 2 });
    }
    Ok(qty_leg2)
}

/// PASO 4 (§LEG 3): cantidad de la pata 3 calculada EXCLUSIVAMENTE del ETH
/// REALMENTE recibido en la pata 2 (nunca la cantidad teórica), floor a
/// stepSize y validación de filtros al BID (la venta se mide a precio de
/// venta) y liquidez del nivel superior.
///
/// BUGFIX: en una VENTA se vende TODO el ETH realmente recibido — `received_eth`
/// YA viene neto de la comisión real de la pata 2 (ver `received_base_amount`),
/// igual que hace [`compute_leg2_from_received`] con el BTC (que no recibe
/// parámetro de comisión). Por eso aquí NO se divide por el precio (la
/// división solo aplica en compras) y NO se vuelve a aplicar comisión (la de
/// la pata 3 se cobra en USDT y la descuenta [`real_net_profit`]). Referencia:
/// el preflight `compute_cycle_sizes_for` tampoco divide `qty_leg3`.
///
/// Devuelve `Err(CycleError)` si no queda ninguna cantidad válida → la pata 3
/// no debe enviarse.
pub fn compute_leg3_from_received(
    received_eth: Decimal,
    bid3: Decimal,
    depth3: Decimal,
    filter_leg3: &SymbolFilter,
) -> Result<Decimal, CycleError> {
    if bid3 <= dec!(0.0) {
        return Err(CycleError::InvalidPrice);
    }
    let qty_leg3 = filter_leg3.normalize_quantity(received_eth);
    filter_leg3
        .validate(qty_leg3, bid3)
        .map_err(|error| CycleError::Filter { leg: 3, error })?;
    if qty_leg3 > depth3 {
        return Err(CycleError::Liquidity { leg: 3 });
    }
    Ok(qty_leg3)
}

/// PASO 4 (§LEG 3): resultado NETO **real** del ciclo con números de los fills
/// — lo que entra por la venta REAL de la pata 3 (bid, neto de comisión)
/// menos el USDT realmente gastado en la pata 1 (`cummulativeQuoteQty`).
/// Estimación conservadora sin dust (misma forma que
/// [`executable_net_profit`]); es el número con el que se verifica que la
/// operación sigue siendo válida antes de enviar la pata 3.
pub fn real_net_profit(
    qty3_real: Decimal,
    bid3: Decimal,
    taker_fee_rate: Decimal,
    quote_spent_leg1: Decimal,
) -> Decimal {
    qty3_real * bid3 * fee_factor(taker_fee_rate) - quote_spent_leg1
}

/// A-3: beneficio **NETO ejecutable** en USDT para cantidades ya flooreadas y
/// validadas (`CycleSizes`): lo que entra por la venta de la pata 3 (bid, neto
/// de comisión) menos lo que sale en la compra de la pata 1 (ask). Los restos
/// de activo (dust BTC/ETH) no se contabilizan → estimación **conservadora**,
/// solo USDT realizado. Es el número con el que debe decidirse ejecutar.
pub fn executable_net_profit(
    sizes: &CycleSizes,
    prices: &CyclePrices,
    taker_fee_rate: Decimal,
) -> Decimal {
    let [btcusdt_ask, _ethbtc_ask, ethusdt_bid] = *prices;
    let proceeds = sizes.qty_leg3 * ethusdt_bid * fee_factor(taker_fee_rate);
    let spent = sizes.qty_leg1 * btcusdt_ask;
    proceeds - spent
}

/// Filtro de un par con fallback a los valores por defecto seguros.
fn filter_for(filters: &HashMap<String, SymbolFilter>, symbol: &str) -> SymbolFilter {
    filters
        .get(symbol)
        .cloned()
        .unwrap_or_else(|| SymbolFilter::default_for(symbol))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_filters() -> HashMap<String, SymbolFilter> {
        let mut map = HashMap::new();
        for symbol in [crate::path::LEG1, crate::path::LEG2, crate::path::LEG3] {
            map.insert(symbol.to_string(), SymbolFilter::default_for(symbol));
        }
        map
    }

    /// Liquidez de nivel superior holgada para los tests (lado de cada operación).
    fn depth_ok() -> CycleDepth {
        [dec!(10.0), dec!(1000.0), dec!(10.0)]
    }

    #[test]
    fn computes_normalized_legs_for_500usdt() {
        let prices = [dec!(100000.0), dec!(0.05), dec!(5000.0)];
        let sizes = compute_cycle_sizes(
            dec!(500.0),
            prices,
            depth_ok(),
            dec!(0.001),
            &default_filters(),
        )
        .expect("ciclo válido");

        assert_eq!(sizes.qty_leg1, dec!(0.005)); // 500 / 100000
        // neto de comisión / 0.05 = ETH
        assert!(sizes.qty_leg2 > Decimal::ZERO);
        assert!(sizes.qty_leg3 > Decimal::ZERO);
    }

    #[test]
    fn rejects_non_positive_prices() {
        let prices = [dec!(0.0), dec!(0.05), dec!(5000.0)];
        assert!(
            compute_cycle_sizes(
                dec!(500.0),
                prices,
                depth_ok(),
                dec!(0.001),
                &default_filters()
            )
            .is_none()
        );
    }

    #[test]
    fn rejects_when_leg_below_min_notional() {
        // Capital tan pequeño que la pata 1 no alcanza minNotional (5 USDT)
        let prices = [dec!(100000.0), dec!(0.05), dec!(5000.0)];
        assert!(
            compute_cycle_sizes(
                dec!(1.0),
                prices,
                depth_ok(),
                dec!(0.001),
                &default_filters()
            )
            .is_none()
        );
    }

    /// Regresión del bug C-1: la pata 3 es una VENTA, su notional se valida con el BID.
    /// Con qty3 = 0.0020 ETH: 0.0020 × 2499.99 = 4.99998 < 5 → None (con el ask
    /// 2500.01 habría pasado: 5.00002 ≥ 5, comportamiento incorrecto).
    #[test]
    fn leg3_notional_validated_with_bid_not_ask() {
        // 13.93 USDT / 120000 → floor 0.00011 BTC → neto 0.0001099175
        // / 0.05 → floor 0.0021 ETH (nocional 0.000105 ≥ 0.0001 BTC ✓)
        // neto 0.002098425 → floor qty3 = 0.0020 ETH
        let base = [dec!(120000.0), dec!(0.05)];

        let con_bid_bajo = [base[0], base[1], dec!(2499.99)];
        assert!(
            compute_cycle_sizes(
                dec!(13.93),
                con_bid_bajo,
                depth_ok(),
                dec!(0.00075),
                &default_filters()
            )
            .is_none(),
            "notional a bid (4.99998) < 5 debe rechazar la pata 3"
        );

        let con_bid_suficiente = [base[0], base[1], dec!(2500.05)];
        let sizes = compute_cycle_sizes(
            dec!(13.93),
            con_bid_suficiente,
            depth_ok(),
            dec!(0.00075),
            &default_filters(),
        )
        .expect("notional a bid (5.0001) ≥ 5 debe permitir el ciclo");
        assert_eq!(sizes.qty_leg1, dec!(0.00011));
        assert_eq!(sizes.qty_leg2, dec!(0.0021));
        assert_eq!(sizes.qty_leg3, dec!(0.0020));
    }

    /// T4 (§18): el ciclo es teóricamente calculable, pero no cabe en la
    /// liquidez del nivel superior → no ejecutable (`None`). Con 13.93 USDT:
    /// qty1 = 0.00011 BTC, qty2 = 0.0021 ETH, qty3 = 0.0020 ETH.
    #[test]
    fn rejects_when_depth_insufficient() {
        let prices = [dec!(120000.0), dec!(0.05), dec!(2500.05)];
        let filters = default_filters();
        let run = |depth: CycleDepth| {
            compute_cycle_sizes(dec!(13.93), prices, depth, dec!(0.00075), &filters)
        };

        // Liquidez suficiente en los 3 lados → calculable
        assert!(run([dec!(1.0), dec!(100.0), dec!(10.0)]).is_some());

        // askQty BTCUSDT (0.00005) < qty1 (0.00011) → rechazo
        assert!(run([dec!(0.00005), dec!(100.0), dec!(10.0)]).is_none());

        // askQty ETHBTC (0.0020) < qty2 (0.0021) → rechazo
        assert!(run([dec!(1.0), dec!(0.0020), dec!(10.0)]).is_none());

        // bidQty ETHUSDT (0.0019) < qty3 (0.0020) → rechazo
        assert!(run([dec!(1.0), dec!(100.0), dec!(0.0019)]).is_none());

        // Liquidez desconocida (0) → conservador, rechazo
        assert!(run([dec!(0.0), dec!(0.0), dec!(0.0)]).is_none());
    }

    /// SEGUNDA ETAPA §REGLA FUNDAMENTAL: `compute_cycle_sizes_for` usa los
    /// FILTROS de los símbolos que se le pasan (no los canónicos). Con step
    /// 0.1 en "AAAUSDT": floor(13.93/0.55) = 25.3, no 25.32727 (step 0.00001
    /// del default de BTCUSDT).
    #[test]
    fn for_variant_uses_passed_symbols_filters() {
        let mut filters = HashMap::new();
        filters.insert(
            "AAAUSDT".to_string(),
            SymbolFilter {
                symbol: "AAAUSDT".to_string(),
                min_qty: dec!(0.1),
                max_qty: dec!(1000000.0),
                step_size: dec!(0.1),
                tick_size: dec!(0.01),
                min_notional: dec!(5.0),
            },
        );
        let prices = [dec!(0.55), dec!(0.02), dec!(0.01133)];
        let depth = [dec!(1000.0), dec!(100000.0), dec!(100000.0)];

        let sizes = compute_cycle_sizes_for(
            dec!(13.93),
            prices,
            depth,
            dec!(0.00075),
            &filters,
            ["AAAUSDT", "BBBAAA", "BBBUSDT"],
        )
        .expect("ciclo válido");

        assert_eq!(sizes.qty_leg1, dec!(25.3)); // floor a step 0.1 del símbolo real
        // Sin símbolos (variante canónica) usaría default_for(BTCUSDT): 25.32727
        let canonico = compute_cycle_sizes(dec!(13.93), prices, depth, dec!(0.00075), &filters)
            .expect("ciclo válido con defaults canónicos");
        assert_eq!(canonico.qty_leg1, dec!(25.32727));
    }

    /// A-3: beneficio ejecutable = salida neta (pata 3, a bid y con comisión)
    /// menos entrada (pata 1, a ask), sobre cantidades flooreadas de 13.93 USDT.
    #[test]
    fn computes_executable_net_profit() {
        let sizes = CycleSizes {
            qty_leg1: dec!(0.00011),
            qty_leg2: dec!(0.0021),
            qty_leg3: dec!(0.0020),
        };
        let fee = dec!(0.00075);

        // Escenario NO rentable: 0.0020 × 2500.05 × 0.99925 − 0.00011 × 120000
        let rentas_bajas = [dec!(120000.0), dec!(0.05), dec!(2500.05)];
        assert_eq!(
            executable_net_profit(&sizes, &rentas_bajas, fee),
            dec!(4.996349925) - dec!(13.2)
        );

        // Escenario rentable: 0.0020 × 7000 × 0.99925 − 13.2 = 13.9895 − 13.2
        let rentable = [dec!(120000.0), dec!(0.05), dec!(7000.0)];
        assert_eq!(executable_net_profit(&sizes, &rentable, fee), dec!(0.7895));
    }

    /// PASO 3: la pata 2 se dimensiona con el BTC REALMENTE recibido en la
    /// pata 1 (0.00011 − comisión 0.000000011 = 0.000109989), con floor a
    /// stepSize 0.0001 y filtros de ETHBTC: 0.000109989 / 0.05 = 0.00219978
    /// → 0.0021 ETH (notional 0.000105 ≥ 0.0001 BTC).
    #[test]
    fn leg2_from_received_uses_real_amount() {
        let filter = SymbolFilter::default_for("ETHBTC");
        let qty = compute_leg2_from_received(dec!(0.000109989), dec!(0.05), dec!(1000.0), &filter)
            .expect("cantidad válida");
        assert_eq!(qty, dec!(0.0021));
    }

    /// PASO 3: si el recibido real no alcanza minNotional (o minQty) al hacer
    /// floor, la pata 2 NO es ejecutable → Err (sin orden enviada).
    #[test]
    fn leg2_from_received_rejects_below_min_notional() {
        let filter = SymbolFilter::default_for("ETHBTC");
        // 0.000009 / 0.05 = 0.00018 → floor 0.0001 → notional 0.000005 < 0.0001
        let err = compute_leg2_from_received(dec!(0.000009), dec!(0.05), dec!(1000.0), &filter)
            .expect_err("notional por debajo del mínimo");
        assert!(matches!(
            err,
            CycleError::Filter {
                leg: 2,
                error: crate::rules::FilterError::MinNotional
            }
        ));

        // Recibido real = 0 (o negativo) → floor 0 → minQty
        let err = compute_leg2_from_received(Decimal::ZERO, dec!(0.05), dec!(1000.0), &filter)
            .expect_err("sin recibido no hay pata 2");
        assert!(matches!(
            err,
            CycleError::Filter {
                leg: 2,
                error: crate::rules::FilterError::MinQty
            }
        ));
    }

    /// PASO 3: la cantidad real no puede exceder la liquidez del nivel
    /// superior (0 = desconocida → rechazo conservador).
    #[test]
    fn leg2_from_received_rejects_insufficient_depth() {
        let filter = SymbolFilter::default_for("ETHBTC");
        let err = compute_leg2_from_received(dec!(0.000109989), dec!(0.05), dec!(0.0020), &filter)
            .expect_err("qty 0.0021 > depth 0.0020");
        assert!(matches!(err, CycleError::Liquidity { leg: 2 }));

        let err = compute_leg2_from_received(dec!(0.000109989), dec!(0.05), Decimal::ZERO, &filter)
            .expect_err("depth desconocida = rechazo");
        assert!(matches!(err, CycleError::Liquidity { leg: 2 }));
    }

    /// PASO 3: precio del par no positivo → InvalidPrice.
    #[test]
    fn leg2_from_received_rejects_invalid_price() {
        let filter = SymbolFilter::default_for("ETHBTC");
        let err = compute_leg2_from_received(dec!(0.00011), Decimal::ZERO, dec!(1000.0), &filter)
            .expect_err("precio 0");
        assert!(matches!(err, CycleError::InvalidPrice));
    }

    /// PASO 4 (BUGFIX): la pata 3 vende TODO el ETH REALMENTE recibido en la
    /// pata 2 — ya neto de su comisión real. Sin dividir por el precio (es una
    /// venta) y sin recomectar comisión. Regresión con 13.93 USDT: con el
    /// antiguo `received × 0.999 / bid` el qty3 quedaba en 0 y la pata 3
    /// nunca podría ejecutarse (MinQty → rollback tras pagar 2 comisiones).
    #[test]
    fn leg3_from_received_sells_all_real_received_without_dividing() {
        let filter = SymbolFilter {
            min_notional: dec!(0.01), // relajado para aislar el sizing
            ..SymbolFilter::default_for("ETHUSDT")
        };

        // Regresión realista: 0.0064935 ETH recibidos (13.93 USDT → qty2
        // 0.0065 menos su comisión), bid 2100 → floor 0.0064 (NOTA: el
        // antiguo cálculo daba 3.09e-6 → floor 0 → MinQty).
        let qty = compute_leg3_from_received(dec!(0.0064935), dec!(2100.0), dec!(10.0), &filter)
            .expect("cantidad válida con 13.93 USDT");
        assert_eq!(qty, dec!(0.0064));

        // 0.05 ETH exactos → floor 0.05 (step 0.0001, sin tocar precio)
        let qty = compute_leg3_from_received(dec!(0.05), dec!(100.0), dec!(1000.0), &filter)
            .expect("cantidad válida");
        assert_eq!(qty, dec!(0.05));

        // recibido no múltiplo del step → floor hacia abajo (nunca hacia arriba)
        let qty = compute_leg3_from_received(dec!(0.00657), dec!(100.0), dec!(1000.0), &filter)
            .expect("cantidad válida");
        assert_eq!(qty, dec!(0.0065));
    }

    /// PASO 4: la pata 3 rechaza precio, recibido y liquidez inválidos.
    #[test]
    fn leg3_from_received_rejects_invalid_inputs() {
        let filter = SymbolFilter::default_for("ETHUSDT");

        // precio 0 → InvalidPrice
        assert!(matches!(
            compute_leg3_from_received(dec!(0.01), Decimal::ZERO, dec!(10.0), &filter),
            Err(CycleError::InvalidPrice)
        ));

        // recibido 0 → floor 0 → MinQty
        assert!(matches!(
            compute_leg3_from_received(Decimal::ZERO, dec!(2500.0), dec!(10.0), &filter),
            Err(CycleError::Filter { leg: 3, .. })
        ));

        // liquidez desconocida (0) con cantidad que sí pasa filtros → Liquidity
        assert!(matches!(
            compute_leg3_from_received(dec!(10.0), dec!(2500.0), Decimal::ZERO, &filter),
            Err(CycleError::Liquidity { leg: 3 })
        ));
    }

    /// PASO 4: NETO real = venta REAL (bid, neto de comisión) − USDT realmente
    /// gastado en la pata 1 (`cummulativeQuoteQty` del fill).
    #[test]
    fn computes_real_net_profit_from_fill_numbers() {
        // Vendido real 0.0008 ETH a 2500.05 con 0.1% de comisión:
        // 0.0008 × 2500.05 × 0.999 = 1.99803996 → frente a 13.2000132 gastados: pérdida
        let net = real_net_profit(dec!(0.0008), dec!(2500.05), dec!(0.001), dec!(13.2000132));
        assert_eq!(net, dec!(1.99803996) - dec!(13.2000132));
        assert!(net < Decimal::ZERO);

        // Escenario rentable: vende 0.0060 ETH a 2500.05 gastando 13.93 USDT
        let net = real_net_profit(dec!(0.0060), dec!(2500.05), dec!(0.001), dec!(13.93));
        assert_eq!(net, dec!(14.9852997) - dec!(13.93));
        assert!(net > Decimal::ZERO);
    }

    /// PASO 10 (ítem 1): TRADING_TAKER_FEE_RATE = 0.001 (0.1000%) aplicado en
    /// las 3 patas del triángulo con el capital real de 13.93 USDT: factor
    /// neto 0.999 por pata en el sizing de las compras y en el neto de la
    /// venta (única fuente `fee_factor`, sin comisión escondida).
    #[test]
    fn taker_fee_0_1000_pct_applies_on_three_legs() {
        // 0.001 = 0.1000% → sobreviven 0.999 por pata
        assert_eq!(fee_factor(dec!(0.001)), dec!(0.999));

        let prices = [dec!(60000.0), dec!(0.0334), dec!(2200.0)];
        let depth = [dec!(1.0), dec!(10.0), dec!(10.0)];
        let sizes = compute_cycle_sizes_for(
            dec!(13.93),
            prices,
            depth,
            dec!(0.001),
            &default_filters(),
            [crate::path::LEG1, crate::path::LEG2, crate::path::LEG3],
        )
        .expect("ciclo válido con 13.93 USDT");

        // Pata 1: floor(13.93 / 60000, step 1e-5) = 0.00023 — sin fee aquí:
        // la comisión de la pata 1 se descuenta del BTC recibido y por eso
        // reduce la pata 2.
        assert_eq!(sizes.qty_leg1, dec!(0.00023));
        // Pata 2: floor(0.00023 × 0.999 / 0.0334, step 1e-4) = 0.0068
        assert_eq!(sizes.qty_leg2, dec!(0.0068));
        // Pata 3: floor(0.0068 × 0.999, step 1e-4) = 0.0067
        assert_eq!(sizes.qty_leg3, dec!(0.0067));

        // Neto ejecutable: venta a BID × 0.999 (3ª comisión) − compra a ASK.
        let net = executable_net_profit(&sizes, &prices, dec!(0.001));
        assert_eq!(
            net,
            dec!(0.0067) * dec!(2200.0) * dec!(0.999) - dec!(0.00023) * dec!(60000.0)
        );
        assert!(net > Decimal::ZERO, "con estos precios el neto es positivo");

        // Sin la comisión de la pata 3 el neto subiría un 0.1% del bruto de
        // venta → la tercera comisión sí está aplicada en el neto.
        let sin_fee3 = executable_net_profit(&sizes, &prices, Decimal::ZERO);
        assert_eq!(sin_fee3 - net, dec!(0.0067) * dec!(2200.0) * dec!(0.001));
    }
}
