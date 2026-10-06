use domain::path::{LEG1, LEG2, LEG3, PATH_SYMBOL};
use domain::rules::{SymbolFilter, slippage_ratio};
use engine::startup::EngineInstance;
use exchange::{BinanceRestClient, OrderResponse, OrderSide, OrderType};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use storage::{ArbitrageRecord, AuditEventType, OrderAudit, Storage};

use super::{App, ExecutionReport, ExecutionState, LegRow, OperationMode};

/// PASO 1 (§Revalidación LIVE): resultado de la revalidación hecha justo
/// antes de LEG 1 — cantidades recalculadas, los precios EXACTOS usados en el
/// sizing (también la referencia para medir el slippage real de cada fill) y
/// los nets con los que se aprobó la ráfaga.
struct Leg1Revalidation {
    sizes: domain::cycle::CycleSizes,
    prices: domain::cycle::CyclePrices,
    /// Liquidez del nivel superior en cada lado — PASO 3 la reutiliza para
    /// dimensionar la pata 2 con el BTC realmente recibido.
    depth: domain::cycle::CycleDepth,
    exec_net: Decimal,
    worst_net: Decimal,
    /// Capital usado en el sizing: `min(saldo, max_order_amount)` — tope de
    /// "máximo tamaño por burst" (PASO 7) y base de los porcentajes del
    /// umbral, congelado antes de cualquier refresh a mitad de ráfaga.
    capital_base: Decimal,
}

/// PASO 4 (§LEG 3): resultado de las validaciones previas al envío de la
/// pata 3, con números reales de los fills y un ticker fresco.
struct Leg3Revalidation {
    /// Cantidad REAL a vender: ETH recibido en la pata 2, flooreado y validado.
    qty3: Decimal,
    /// BID fresco con el que se decide (y referencia de slippage de la pata 3).
    bid: Decimal,
    /// Resultado NETO real recalculado con los números de los fills.
    real_net: Decimal,
}

/// PASO 2: precio medio REAL de un fill = `cummulativeQuoteQty / executedQty`
/// (en una orden MARKET el campo `price` llega "0"). Redondeado a 8 decimales
/// de precio. `None` si no hay dividendo válido.
fn avg_fill_price(o: &OrderResponse) -> Option<Decimal> {
    let quote = o.cummulative_quote_qty.parse::<Decimal>().ok()?;
    let qty = o.executed_qty.parse::<Decimal>().ok()?;
    if qty <= dec!(0.0) {
        return None;
    }
    Some((quote / qty).round_dp(8))
}

/// PASO 2: comisión REAL de un fill (suma por activo desde myTrades) formateada
/// para el audit: ("0.000000011", "BTC"). Con varios activos se unen
/// ("0.5 + 0.000000011", "BNB+BTC") — caso prácticamente imposible.
fn commission_fields(
    commission: &Option<Vec<(Decimal, String)>>,
) -> (Option<String>, Option<String>) {
    let sums = match commission {
        Some(s) if !s.is_empty() => s,
        _ => return (None, None),
    };
    let amounts = sums
        .iter()
        .map(|(a, _)| a.to_string())
        .collect::<Vec<_>>()
        .join(" + ");
    let assets = sums
        .iter()
        .map(|(_, a)| a.as_str())
        .collect::<Vec<_>>()
        .join("+");
    (Some(amounts), Some(assets))
}

/// PASO 3 (núcleo; usado ya en PASO 2): activo REALMENTE recibido en un BUY =
/// ejecutado menos la comisión si se cobró en el propio activo base (Binance
/// la descuenta de lo recibido); si se cobró en otro activo (BNB/USDT) el base
/// recibido es íntegro. Nunca devuelve negativo.
fn received_base_amount(
    executed: Decimal,
    commission: &Option<Vec<(Decimal, String)>>,
    base_asset: &str,
) -> Decimal {
    let fee_in_base = commission
        .as_ref()
        .and_then(|sums| sums.iter().find(|(_, a)| a == base_asset))
        .map(|(amt, _)| *amt)
        .unwrap_or(dec!(0.0));
    (executed - fee_in_base).max(dec!(0.0))
}

/// PASO 10 (ítems 6-7): clasificación de un fill FINAL según lo ejecutado
/// frente a lo solicitado — única fuente usada por las 3 patas. `Zero` = no
/// se ejecutó nada (orden aceptada sin fill → FALLA); `Partial` = 0 <
/// ejecutado < solicitado (NO se continúa, va a recuperación); `Full` =
/// completo. Los datos no parseables conservan el criterio previo (sin
/// inventar fills).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FillClass {
    Zero,
    Partial,
    Full,
}

/// PASO 10 (ítems 6-7): decide a partir de `executedQty`/`origQty` de la
/// respuesta FINAL de la orden — lógica pura sobre strings de la API.
fn classify_fill(executed_qty: &str, orig_qty: &str) -> FillClass {
    let exec = executed_qty.parse::<Decimal>().unwrap_or_default();
    if exec <= dec!(0.0) {
        return FillClass::Zero;
    }
    let orig = orig_qty.parse::<Decimal>().unwrap_or_default();
    if exec < orig {
        FillClass::Partial
    } else {
        FillClass::Full
    }
}

/// PASO 10 (ítem 12): cantidad SEGURA a vender en un rollback = el mínimo
/// entre lo planificado y el saldo REAL libre del activo, ambos flooreados a
/// stepSize. Nunca se envía más de lo planificado ni más del disponible: la
/// orden de recuperación no puede exceder el saldo real (A-4).
fn rollback_sell_qty(planned: Decimal, real_free: Decimal, filter: &SymbolFilter) -> Decimal {
    filter
        .normalize_quantity(planned)
        .min(filter.normalize_quantity(real_free))
}

/// PASO 2: instante del fill confirmado — `transactTime` del POST si la
/// respuesta lo trae; si el estado vino de GET /api/v3/order (sin ese campo),
/// el momento de la confirmación.
fn fill_time(o: &OrderResponse) -> u64 {
    if o.transact_time > 0 {
        o.transact_time
    } else {
        Storage::get_timestamp_ms()
    }
}

/// PASO 6: snapshot POR ACTIVO del portfolio (los4 grupos que rastrea `App`,
/// los mismos que usa `total_value`). Es el `portfolio_before`/`portfolio_after`
/// del P&L real.
#[derive(Debug, Clone, Copy)]
struct PortfolioSnapshot {
    usdt: Decimal,
    btc: Decimal,
    eth: Decimal,
    others_usd: Decimal,
    total: Decimal,
}

/// PASO 6: acumula una comisión REAL de un fill (amount, asset) en el agregado
/// por activo de la ráfaga — misma entrada para varios fills del mismo activo.
fn accumulate_commission(
    acc: &mut Vec<(String, Decimal)>,
    commission: &Option<Vec<(Decimal, String)>>,
) {
    let Some(entries) = commission else {
        return;
    };
    for (amount, asset) in entries {
        match acc.iter_mut().find(|(a, _)| a.as_str() == asset.as_str()) {
            Some(slot) => slot.1 += *amount,
            None => acc.push((asset.clone(), *amount)),
        }
    }
}

/// PASO 6: valor en USDT de las comisiones acumuladas. USDT cuenta 1:1 y
/// BTC/ETH al precio de cierre; cualquier otro activo (p. ej. BNB) queda en el
/// segundo elemento SIN convertir — nunca se inventa un tipo de cambio.
/// Precio de cierre ≤ 0 también deja el activo sin convertir (cero no es precio).
fn commissions_in_usdt(
    commissions: &[(String, Decimal)],
    btc_price: Decimal,
    eth_price: Decimal,
) -> (Decimal, Vec<(String, Decimal)>) {
    let mut total = Decimal::ZERO;
    let mut unconverted = Vec::new();
    for (asset, amount) in commissions {
        let price = match asset.as_str() {
            "USDT" => Some(Decimal::ONE),
            "BTC" if btc_price > Decimal::ZERO => Some(btc_price),
            "ETH" if eth_price > Decimal::ZERO => Some(eth_price),
            _ => None,
        };
        match price {
            Some(p) => total += *amount * p,
            None => match unconverted.iter_mut().find(|(a, _)| a == asset) {
                Some(slot) => slot.1 += *amount,
                None => unconverted.push((asset.clone(), *amount)),
            },
        }
    }
    (total, unconverted)
}

/// PASO 6: **EXECUTED** — diferencia REAL de USDT entre lo que salió y lo que
/// entró en las órdenes ejecutadas (`cummulativeQuoteQty` de LEG 1 y LEG 3),
/// menos la comisión real convertida. No incluye dust ni el valor de otros
/// activos: eso pertenece a REALIZED.
fn executed_net_profit(
    spent_usdt: Decimal,
    received_usdt: Decimal,
    commissions: &[(String, Decimal)],
    btc_price: Decimal,
    eth_price: Decimal,
) -> Decimal {
    received_usdt - spent_usdt - commissions_in_usdt(commissions, btc_price, eth_price).0
}

impl App {
    /// Disparo manual (`T`) o simulación de fallo (`F`): evalúa primero la
    /// rentabilidad del ciclo con los precios actuales (mismo umbral que el
    /// trigger automático, vía `Engine::evaluate`) y solo ejecuta si la supera;
    /// si no, bloquea la ráfaga y deja aviso en el log.
    pub async fn try_manual_burst(&mut self, key: char) {
        // PASO 8 (§Modo de operación): fuera de MANUAL no hay trigger manual —
        // en OBSERVE el bot es solo análisis. La guía de recuperación apunta a
        // '[P]' (y vía '[R]' si el breaker fue quien forzó OBSERVE).
        if !self.mode.can_manual() {
            let reason = format!(
                "'{}': MODO {} (solo análisis) — ninguna orden enviada. Pulsa '[P]' para pasar a MANUAL (si el breaker está activo: primero '[R]').",
                key,
                self.mode.as_str()
            );
            self.push_log(format!("⛔ {}", reason));
            self.reject_execution(&reason);
            return;
        }

        // PASO 0 (§Comisión): sin comisión verificada no se evalúa siquiera
        // la rentabilidad — la ejecución LIVE está bloqueada.
        if let Some(reason) = self.commission_block.clone() {
            self.push_log(format!(
                "⛔ '{}': EJECUCIÓN BLOQUEADA (comisión): {}",
                key, reason
            ));
            self.reject_execution(&format!("'{}': comisión — {}", key, reason));
            return;
        }

        // Precios incompletos: aún no hay nada que evaluar
        if self
            .ticker_prices
            .iter()
            .any(|p| p == "0.00" || p.is_empty())
        {
            let msg = format!(
                "⛔ '{}': precios incompletos (esperando BTCUSDT/ETHBTC/ETHUSDT) — ráfaga NO ejecutada.",
                key
            );
            self.logs.push(msg.clone());
            self.reject_execution(&msg);
            return;
        }

        let evaluated = match &mut self.engine {
            EngineInstance::Testnet(e) => e.evaluate(&self.path, self.initial_amount),
            EngineInstance::Mock(e) => e.evaluate(&self.path, self.initial_amount),
        };

        match evaluated {
            Ok(Some(opp)) => {
                let sim = if key == 'F' {
                    " (sim fallo pata 3)"
                } else {
                    ""
                };
                self.logs.push(format!(
                    "✅ '{}': ciclo estimado {:+.4} USDT ({:+.3}%) ≥ umbral {:.2}% -> ejecutando ráfaga{}...",
                    key,
                    opp.net_profit,
                    opp.profit_percentage * dec!(100.0),
                    self.min_profit_threshold * dec!(100.0),
                    sim
                ));
                self.execute_protected_burst(key == 'F', false).await;
            }
            Ok(None) => {
                let msg = format!(
                    "⛔ '{}': BLOQUEADA — el ciclo no supera el umbral mínimo ({:.2}% neto post-comisiones) o no es evaluable. Ajusta TRADING_MIN_PROFIT_THRESHOLD si procede.",
                    key,
                    self.min_profit_threshold * dec!(100.0)
                );
                self.logs.push(msg.clone());
                self.reject_execution(&msg);
            }
            Err(e) => {
                let msg = format!("⚠️ '{}': evaluación cancelada por el motor: {:?}.", key, e);
                self.logs.push(msg.clone());
                self.reject_execution(&msg);
            }
        }
    }

    /// PASO 1 (§Revalidación LIVE): revalida y recalcula TODO justo antes de
    /// LEG 1. No se confía en el cálculo del scanner (hecho milisegundos
    /// antes): aquí se comprueban de nuevo (1) saldo fresco ya sincronizado
    /// por `refresh_state`, (2-3) ticker por ticker con antigüedad máxima
    /// `TRADING_TICKER_MAX_AGE_MS`, (4) lados correctos BID/ASK con valores
    /// positivos y ask ≥ bid, (5) bidQty/askQty del MISMO lado de cada
    /// operación, (6) filtros Binance utilizables, (7) saldo > 0 con
    /// minNotional validado en el sizing, (8) cantidades RECALCULADAS con
    /// floor por stepSize, (9) comisión efectiva real (verificada por el
    /// guard del PASO 0: `taker_fee_rate` == `takerCommission`), (10) peor
    /// caso con `max_slippage_tolerance` adverso en las 3 patas y (11-12)
    /// beneficio NETO ejecutable ≥ umbral, rechazando si algo deja de cumplir.
    ///
    /// Devuelve `Err(motivo)` (§14 cuando aplica) = no se envía NINGUNA orden.
    fn revalidate_before_leg1(&self) -> Result<Leg1Revalidation, String> {
        let now = common::time::now_ms();
        let max_age = self.ticker_max_age_ms;

        // (2-4) Datos frescos por símbolo: presente, bid/ask > 0, ask ≥ bid y
        // no más viejo que la frescura máxima (motivos §14: NO_TICKER /
        // INVALID_TICKER / STALE_TICKER).
        let t1 = self
            .ticker_store
            .validated(LEG1, now, max_age)
            .map_err(|m| format!("{}: {}", LEG1, m))?;
        let t2 = self
            .ticker_store
            .validated(LEG2, now, max_age)
            .map_err(|m| format!("{}: {}", LEG2, m))?;
        let t3 = self
            .ticker_store
            .validated(LEG3, now, max_age)
            .map_err(|m| format!("{}: {}", LEG3, m))?;

        // (4-5) Lados correctos de cada operación: compras al ASK con su
        // askQty, venta al BID con su bidQty (C-1/A-2): precios y liquidez del
        // MISMO lado al que se ejecutará.
        let prices: domain::cycle::CyclePrices = [t1.ask_price, t2.ask_price, t3.bid_price];
        let depth: domain::cycle::CycleDepth = [t1.ask_qty, t2.ask_qty, t3.bid_qty];

        // (1/7) Saldo fresco (sincronizado en refresh_state justo antes);
        // sin USDT disponible no hay ciclo que evaluar.
        if self.initial_amount <= Decimal::ZERO {
            return Err("saldo USDT disponible = 0".to_string());
        }

        // (6) Filtros Binance de los 3 pares utilizables (si exchangeInfo
        // falló, refresh_state dejó los defaults seguros precargados).
        for sym in [LEG1, LEG2, LEG3] {
            let f = self
                .symbol_filters
                .get(sym)
                .ok_or_else(|| format!("sin filtros de exchangeInfo para {}", sym))?;
            if f.step_size <= Decimal::ZERO
                || f.min_qty <= Decimal::ZERO
                || f.min_notional <= Decimal::ZERO
            {
                return Err(format!(
                    "filtros inválidos para {} (stepSize/minQty/minNotional)",
                    sym
                ));
            }
        }

        // (8) Tamaño MÁXIMO por ráfaga (PASO 7): el capital de sizing es el
        // menor entre el USDT realmente disponible (refresh_state previo) y
        // `max_order_amount` (TRADING_MAX_ORDER_AMOUNT) — con 13.93 USDT manda
        // el saldo; con saldo grande, el tope. Nunca se intenta operar más
        // dinero del disponible (A-4: order_amount ≤ available_balance).
        let sizing_capital = self.initial_amount.min(self.risk.config.max_order_amount);

        // (8) Cantidades RECALCULADAS: floor por stepSize, validación
        // minQty/minNotional y liquidez del nivel superior en el mismo lado.
        let sizes = domain::cycle::compute_cycle_sizes_for(
            sizing_capital,
            prices,
            depth,
            self.taker_fee_rate,
            &self.symbol_filters,
            [LEG1, LEG2, LEG3],
        )
        .map_err(|e| format!("sizing rechazado: {:?}", e))?;

        // (9) Comisión efectiva: el guard del PASO 0 acaba de comprobar en
        // refresh_state que `taker_fee_rate` == comisión real de la cuenta.

        // (11) Beneficio NETO ejecutable recalculado sobre ESTAS cantidades
        // (§13: se compara el neto, nunca el bruto).
        let exec_net = domain::cycle::executable_net_profit(&sizes, &prices, self.taker_fee_rate);
        let exec_pct = exec_net / sizing_capital;
        if exec_pct < self.min_profit_threshold {
            return Err(format!(
                "beneficio neto {:+.4} USDT ({:+.3}%) < umbral {:.2}% (PROFIT_BELOW_THRESHOLD)",
                exec_net,
                exec_pct * dec!(100.0),
                self.min_profit_threshold * dec!(100.0)
            ));
        }

        // (10) Slippage: peor caso con la tolerancia adversa en las 3 patas
        // (compras más caras, venta más barata), re-evaluando con el MISMO
        // motor — nunca se asume slippage = 0 (§11).
        let tol = self.risk.config.max_slippage_tolerance;
        let stressed: domain::cycle::CyclePrices = [
            prices[0] * (Decimal::ONE + tol),
            prices[1] * (Decimal::ONE + tol),
            prices[2] * (Decimal::ONE - tol),
        ];
        let worst_net = domain::cycle::compute_cycle_sizes_for(
            sizing_capital,
            stressed,
            depth,
            self.taker_fee_rate,
            &self.symbol_filters,
            [LEG1, LEG2, LEG3],
        )
        .map(|s| domain::cycle::executable_net_profit(&s, &stressed, self.taker_fee_rate))
        .map_err(|e| {
            format!(
                "peor caso con slippage no evaluable (SLIPPAGE_TOO_HIGH): {:?}",
                e
            )
        })?;
        if worst_net < Decimal::ZERO {
            return Err(format!(
                "peor caso con slippage {:+.4} USDT < 0 (SLIPPAGE_TOO_HIGH)",
                worst_net
            ));
        }

        Ok(Leg1Revalidation {
            sizes,
            prices,
            depth,
            exec_net,
            worst_net,
            capital_base: sizing_capital,
        })
    }

    /// PASO 4 (§LEG 3): antes de enviar la pata 3 se comprueba — saldo ETH
    /// REAL fresco (reconsulta de cuenta + comisión re-verificada), ticker
    /// fresco del ETHUSDT (bid + bidQty con antigüedad máxima), liquidez,
    /// filtros Binance y se recalcula el resultado NETO real con los números
    /// de los fills, verificando que la operación SIGUE siendo válida
    /// (≥ umbral sobre el capital de partida del ciclo).
    ///
    /// Devuelve `Err(motivo)` = la pata 3 NO se envía.
    async fn revalidate_before_leg3(
        &mut self,
        received_eth: Decimal,
        filter_leg3: &SymbolFilter,
        capital_base: Decimal,
        quote_spent_leg1: Decimal,
    ) -> Result<Leg3Revalidation, String> {
        // (saldo) saldo REAL fresco: una sola llamada de cuenta (sin volver a
        // bajar exchangeInfo). Si la consulta falla, los saldos quedan
        // desactualizados y el chequeo `eth_balance ≥ qty3` de más abajo los
        // detecta en la mayoría de los casos (fail-closed).
        self.fetch_real_balances().await;

        // Comisión re-verificada contra la cuenta en este mismo refresh (PASO 0)
        // — si acaba de divergir, no se continúa el ciclo.
        if let Some(reason) = self.commission_block.clone() {
            return Err(format!("comisión real desincronizada: {}", reason));
        }
        let eth_real = self.eth_balance;

        // (ticker + liquidez) frescura máxima del mismo lado de la venta:
        // BID con su bidQty (motivos §14 si falta/está viejo).
        let now = common::time::now_ms();
        let t3 = self
            .ticker_store
            .validated(LEG3, now, self.ticker_max_age_ms)
            .map_err(|m| format!("{}: {}", LEG3, m))?;

        // (filtros) cantidad REAL a vender: TODO el ETH recibido en la pata 2
        // (ya neto de su comisión real) → floor a step + minQty/notional al
        // BID + liquidez. BUGFIX: sin dividir por el precio (es una venta) ni
        // recomectar comisión (la de esta pata la descuenta `real_net_profit`).
        let qty3_real = domain::cycle::compute_leg3_from_received(
            received_eth,
            t3.bid_price,
            t3.bid_qty,
            filter_leg3,
        )
        .map_err(|e| format!("pata 3 no válida: {:?}", e))?;

        // (saldo) lo que se va a vender no puede exceder el saldo real de ETH.
        if qty3_real > eth_real {
            return Err(format!(
                "saldo ETH real insuficiente: {} < cantidad a vender {}",
                eth_real, qty3_real
            ));
        }

        // (resultado) NETO real: venta REAL a BID neto de comisión − USDT
        // realmente gastado en la pata 1. La operación sigue siendo válida
        // solo si ≥ umbral sobre el capital de partida (mismo criterio que la
        // revalidación previa a la pata 1).
        let real_net = domain::cycle::real_net_profit(
            qty3_real,
            t3.bid_price,
            self.taker_fee_rate,
            quote_spent_leg1,
        );
        let real_pct = if capital_base > Decimal::ZERO {
            real_net / capital_base
        } else {
            Decimal::ZERO
        };
        if real_pct < self.min_profit_threshold {
            return Err(format!(
                "resultado real {:+.4} USDT ({:+.3}%) < umbral {:.2}% (NET_REAL_BELOW_THRESHOLD)",
                real_net,
                real_pct * dec!(100.0),
                self.min_profit_threshold * dec!(100.0)
            ));
        }

        Ok(Leg3Revalidation {
            qty3: qty3_real,
            bid: t3.bid_price,
            real_net,
        })
    }

    /// Ejecuta la ráfaga triangular de 3 órdenes con protección de riesgo y
    /// auditoría. Si alguna pata falla, dispara el rollback compartido.
    pub async fn execute_protected_burst(&mut self, force_leg3_fail: bool, is_auto: bool) {
        // PASO 7 (§Parada de emergencia): mecanismo explícito para detener
        // nuevas ejecuciones — se comprueba ANTES de cualquier llamada a red
        // y cubre los dos disparadores ([T] manual y trigger automático).
        if self.emergency_stop {
            let reason =
                "PARADA DE EMERGENCIA ACTIVA — ninguna orden se envía (pulsa 'X' para desarmar)."
                    .to_string();
            self.push_log(format!("🛑🛑 {}", reason));
            self.reject_execution(&reason);
            return;
        }

        // A-4: saldos y filtros FRESCOS antes de decidir: el sizing, el gate
        // ejecutable (A-3) y el circuit breaker usan el USDT realmente
        // disponible (initial_amount = usdt_free), no el valor cacheado de
        // arranque. Con el floor de la pata 1 esto garantiza
        // `order_amount ≤ available_balance`. En modo Mock no hay REST y no
        // hace nada (el burst aborta igualmente más abajo).
        self.refresh_state().await;

        // PASO 0 (§Comisión): autoridad FINAL del bloqueo — aquí la comisión
        // acaba de re-verificarse contra la cuenta en refresh_state (A-9/PASO 0).
        // Es el único punto por el que pasan el disparo manual [T] y el trigger
        // automático: si hay discrepancia, no se envía NINGUNA orden.
        if let Some(reason) = self.commission_block.clone() {
            self.push_log(format!(
                "🛑 EJECUCIÓN BLOQUEADA (comisión): {} — ninguna orden enviada.",
                reason
            ));
            self.reject_execution(&format!("comisión — {}", reason));
            return;
        }

        // PASO 5 (§Recuperación): estados con posición real sin resolver
        // (fills parciales o un rollback que no pudo completarse) → NO se
        // envía ninguna orden nueva hasta que la recuperación cierre.
        if self.execution_state.blocks_new_orders() {
            let reason = format!(
                "estado {} — {}",
                self.execution_state.as_str(),
                self.state_reason
            );
            self.push_log(format!("🛑 EJECUCIÓN BLOQUEADA: {}", reason));
            self.reject_execution(&reason);
            return;
        }

        if self.risk.circuit_breaker_triggered {
            let reason = "Circuit Breaker activo por pérdidas acumuladas".to_string();
            self.conn_logs
                .push(format!("🛑 OPERACIÓN BLOQUEADA: {}", reason));
            self.reject_execution(&reason);
            return;
        }

        let (in_cooldown, remaining_secs) = self.is_in_cooldown();
        if in_cooldown {
            let msg = format!(
                "⏳ OPERACIÓN BLOQUEADA: Cooldown activo por {}s más.",
                remaining_secs
            );
            self.push_log(msg.clone());
            self.reject_execution(&msg);
            return;
        }

        // PASO 1 (§Revalidación LIVE): TODO se vuelve a comprobar y recalcular
        // AQUÍ, justo antes de LEG 1 — no se confía en el cálculo del scanner
        // ni en el de hace milisegundos. Cubre los 12 puntos del paso: saldo
        // fresco (refresh_state previo), ticker por ticker con antigüedad
        // máxima, lados BID/ASK correctos, bidQty/askQty del MISMO lado,
        // filtros Binance, cantidades recalculadas con floor, comisión real
        // verificada (PASO 0), neto ejecutable ≥ umbral y peor caso con
        // slippage ≥ 0. Cualquier fallo → NINGUNA orden enviada.
        let reval = match self.revalidate_before_leg1() {
            Ok(r) => r,
            Err(reason) => {
                self.push_log(format!(
                    "⛔ REVALIDACIÓN LIVE FALLIDA — ninguna orden enviada: {}",
                    reason
                ));
                self.reject_execution(&reason);
                return;
            }
        };
        let Leg1Revalidation {
            sizes,
            prices,
            depth,
            exec_net,
            worst_net,
            capital_base,
        } = reval;
        // PASO 7: `capital_base` viene ya congelado de la revalidación =
        // min(saldo disponible, max_order_amount) — ANTES de que cualquier
        // refresh a mitad de ráfaga reescriba `initial_amount` con el USDT ya
        // gastado en la pata 1. El gate de la pata 3 se mide contra esta base.
        let exec_pct = exec_net / capital_base;
        self.conn_logs.push(format!(
            "💰 Beneficio EJECUTABLE: {:+.4} USDT ({:+.3}% neto) ≥ umbral {:.2}% | peor caso con slippage: {:+.4} USDT (PASO 1)",
            exec_net,
            exec_pct * dec!(100.0),
            self.min_profit_threshold * dec!(100.0),
            worst_net
        ));

        // Cantidades como texto para la API REST de Binance (una sola conversión
        // de los CycleSizes que calcula `domain::cycle`).
        let qty1 = sizes.qty_leg1.to_string();
        let qty2 = sizes.qty_leg2.to_string();
        let qty3 = sizes.qty_leg3.to_string();

        // A-1/PASO 1: precios EXACTOS usados en el sizing (asks de compra +
        // bid de venta) contra los que se mide el slippage real de cada fill
        // (precio medio = cummulativeQuoteQty / executedQty). Proceden de la
        // misma revalidación que generó las cantidades: una única fuente.
        // PASO 4: el precio de decisión de la pata 3 se reemplaza por su BID
        // fresco cuando se valida justo antes de enviarla.
        let mut expected_prices: [Option<Decimal>; 3] =
            [Some(prices[0]), Some(prices[1]), Some(prices[2])];

        // Se clona el cliente (Arc interno en reqwest) para poder pasarlo a helpers
        // que necesitan `&mut self` sin conflicto de borrow.
        let client = match self.rest_client.clone() {
            Some(c) => c,
            None => {
                let reason = "cliente REST no configurado (Modo Mock) — sin órdenes.".to_string();
                self.conn_logs.push(format!("⚠️ {}", reason));
                self.reject_execution(&reason);
                return;
            }
        };

        // A-5/PASO 6: portfolio_before POR ACTIVO pre-ráfaga (USDT + BTC + ETH
        // + otros): los restos de activo (dust) forman parte del resultado real
        // y el Δ registrado debe medir el cambio completo de cartera.
        let pf_before = self.portfolio_snapshot();
        let initial_cap = pf_before.total;
        let mut audit_orders: Vec<OrderAudit> = Vec::new();
        // PASO 6: comisiones REALES acumuladas por activo durante la ráfaga
        // (se llenan al confirmar cada fill y en el rollback).
        let mut commissions_total: Vec<(String, Decimal)> = Vec::new();

        let trigger_tag = if is_auto {
            self.auto_trigger_count += 1;
            // ETAPA 4 (§4): ejecuciones de la sesión AUTO actual (MAX=1);
            // el tag conserva el total histórico #N para el auditoría.
            self.auto_session_executions += 1;
            format!("⚡ TRIGGER AUTOMÁTICO #{}", self.auto_trigger_count)
        } else {
            "🎯 DISPARO MANUAL ('T')".to_string()
        };

        self.conn_logs.push(format!(
            "🚀 {} | Pata1={} BTC | Pata2={} ETH | Pata3={} ETH",
            trigger_tag, qty1, qty2, qty3
        ));

        self.risk.record_auto_burst();

        // PASO 9 (§TUI): a partir de aquí la ráfaga ya no puede abortar sin
        // pasar por un finalize (o por el rollback, que finaliza) — se abre
        // el informe EXECUTION #N con la cartera INICIAL congelada.
        // ETAPA 4 (§4/§10): punto de no retorno — si el disparo es AUTO, el
        // finalize obligará a volver a OBSERVE (MAX_AUTO_EXECUTIONS=1).
        self.auto_demote_pending = is_auto;
        self.begin_execution_report(&trigger_tag, initial_cap, &qty1);

        // 1. PATA 1: BTCUSDT BUY
        self.conn_logs.push(format!(
            "📡 [1/3] POST /api/v3/order (BTCUSDT BUY {})...",
            qty1
        ));
        let res1 = client
            .place_order(LEG1, OrderSide::Buy, OrderType::Market, &qty1, None)
            .await;
        // PASO 2 (§LEG 1): con el orderId en mano se CONSULTA y ESPERA el
        // estado FINAL real de la orden (GET /api/v3/order): executedQty,
        // cummulativeQuoteQty y status se toman de ahí, no del POST.
        let res1 = match res1 {
            Ok(posted) => Ok(self.resolve_final_order_state(&client, LEG1, posted).await),
            Err(e) => Err(e),
        };
        // A-1/PASO 2: executedQty FINAL = 0 → FALLA: sin posición tomada.
        let res1 = match res1 {
            Ok(o1) if classify_fill(&o1.executed_qty, &o1.orig_qty) == FillClass::Zero => {
                Err(format!(
                    "orden aceptada pero executedQty={} final (OrderID {})",
                    o1.executed_qty, o1.order_id
                )
                .into())
            }
            other => other,
        };
        match res1 {
            Ok(o1) => {
                let exec1 = o1.executed_qty.parse::<Decimal>().unwrap_or_default();
                let orig1 = o1.orig_qty.parse::<Decimal>().unwrap_or_default();

                // PASO 2 (§LEG 1): fill PARCIAL (0 < ejecutado < solicitado) →
                // NO se continúa a la pata 2. PASO 5 marca LEG1_PARTIAL y
                // recupera con la lógica de rollback (vende el BTC realmente
                // recibido). La comisión real se lee para saber ese BTC.
                if classify_fill(&o1.executed_qty, &o1.orig_qty) == FillClass::Partial {
                    let commission = self.fetch_fill_commission(&client, LEG1, o1.order_id).await;
                    accumulate_commission(&mut commissions_total, &commission);
                    let avg1 = avg_fill_price(&o1);
                    let (comm_str, asset_str) = commission_fields(&commission);
                    let received = received_base_amount(exec1, &commission, "BTC");
                    self.executed_orders_count += 1;

                    let msg = format!(
                        "🛑 [1/3] FILL PARCIAL (LEG1_PARTIAL): ejecutado {} de {} (OrderID {}) | BTC recibido: {} | precio medio: {} | comisión: {}",
                        exec1,
                        orig1,
                        o1.order_id,
                        received,
                        avg1.map(|p| p.to_string())
                            .unwrap_or_else(|| "n/d".to_string()),
                        comm_str
                            .clone()
                            .unwrap_or_else(|| "desconocida".to_string()),
                    );
                    self.push_log(msg.clone());

                    // PASO 5: fill parcial → estado explícito + recuperación
                    // con la lógica de rollback existente: se vende el BTC
                    // realmente recibido (el rollback lo floor/clampa contra el
                    // saldo REAL antes de enviar).
                    let partial_audit = OrderAudit {
                        leg: 1,
                        symbol: LEG1.to_string(),
                        side: "BUY".to_string(),
                        order_type: "MARKET".to_string(),
                        quantity: qty1.clone(),
                        order_id: Some(o1.order_id),
                        status: "PARTIAL".to_string(),
                        error_message: Some(msg),
                        executed_qty: Some(exec1.to_string()),
                        avg_fill_price: avg1.map(|p| p.to_string()),
                        commission: comm_str,
                        commission_asset: asset_str,
                        filled_at_ms: Some(fill_time(&o1)),
                    };

                    let state = format!(
                        "LEG1_PARTIAL: BTC real {} de {} solicitados (OrderID {})",
                        received, orig1, o1.order_id
                    );
                    self.set_execution_state(ExecutionState::Leg1Partial, state.clone());
                    self.perform_rollback(
                        &client,
                        1,
                        "🔁 RECUPERACIÓN PASO 5 (LEG1_PARTIAL): vendiendo el BTC realmente recibido para cerrar la posición...".to_string(),
                        partial_audit,
                        LEG1,
                        &received.to_string(),
                        state,
                        &trigger_tag,
                        pf_before,
                        &mut commissions_total,
                        audit_orders,
                    )
                    .await;
                    return;
                }

                // A-1: slippage adverso del fill por encima de la tolerancia →
                // posición tomada, abortar la ráfaga y vender el BTC retenido
                // (misma ruta que el fallo de Pata 2).
                if let Some(detail) = self.check_fill_slippage(
                    1,
                    expected_prices[0],
                    &o1.cummulative_quote_qty,
                    &o1.executed_qty,
                    &o1.orig_qty,
                    true,
                ) {
                    let fail_msg = format!(
                        "🛑 SLIPPAGE EN PATA 1 (BTCUSDT): {}. Abortando ráfaga y activando Rollback...",
                        detail
                    );
                    let failed_audit = OrderAudit {
                        leg: 1,
                        symbol: LEG1.to_string(),
                        side: "BUY".to_string(),
                        order_type: "MARKET".to_string(),
                        quantity: qty1.clone(),
                        order_id: Some(o1.order_id),
                        status: "SLIPPAGE_BREACH".to_string(),
                        error_message: Some(detail.clone()),
                        // PASO 2: cantidades/precio reales del fill confirmado
                        // (la comisión no se consulta en la ruta de fallo).
                        executed_qty: Some(exec1.to_string()),
                        avg_fill_price: avg_fill_price(&o1).map(|p| p.to_string()),
                        ..Default::default()
                    };
                    // PASO 5: pata 1 rechazada (slippage) con BTC tomado →
                    // estado explícito antes de entrar en recuperación.
                    self.set_execution_state(
                        ExecutionState::Leg1Failed,
                        format!("SLIPPAGE_BREACH en la pata 1: {}", detail),
                    );
                    self.perform_rollback(
                        &client,
                        1,
                        fail_msg,
                        failed_audit,
                        LEG1,
                        &qty1,
                        detail,
                        &trigger_tag,
                        pf_before,
                        &mut commissions_total,
                        audit_orders,
                    )
                    .await;
                    return;
                }

                // PASO 2 (§LEG 1): fill REAL completo — precio medio desde los
                // totales de la orden y comisión REAL desde myTrades (1
                // reintento por indexación). El BTC recibido real se calcula
                // para dejar constancia (PASO 3 lo usará para dimensionar LEG 2).
                let commission = self.fetch_fill_commission(&client, LEG1, o1.order_id).await;
                accumulate_commission(&mut commissions_total, &commission);
                let avg1 = avg_fill_price(&o1);
                let (comm_str, asset_str) = commission_fields(&commission);
                let received = received_base_amount(exec1, &commission, "BTC");
                // PASO 4: USDT realmente gastado en la pata 1 (quote del fill +
                // comisión si se cobró en USDT) — base del recálculo del neto
                // real antes de enviar la pata 3.
                let quote_spent1: Decimal = o1
                    .cummulative_quote_qty
                    .parse::<Decimal>()
                    .unwrap_or_default()
                    + commission
                        .as_ref()
                        .and_then(|sums| sums.iter().find(|(_, a)| a == "USDT").map(|(v, _)| *v))
                        .unwrap_or(dec!(0.0));

                self.conn_logs.push(format!(
                    "✅ [1/3] Orden BTCUSDT OK | OrderID: {} | estado: {} | ejecutado: {} de {} | precio medio: {}",
                    o1.order_id,
                    o1.status,
                    exec1,
                    orig1,
                    avg1.map(|p| p.to_string())
                        .unwrap_or_else(|| "n/d".to_string()),
                ));
                match (&comm_str, &asset_str) {
                    (Some(c), Some(a)) => self.conn_logs.push(format!(
                        "💰 [1/3] Comisión REAL: {} {} (myTrades) | BTC realmente recibido: {}",
                        c, a, received
                    )),
                    _ => self.conn_logs.push(
                        "⚠️ [1/3] Comisión REAL no disponible (myTrades) — registrada como desconocida."
                            .to_string(),
                    ),
                }
                self.executed_orders_count += 1;

                audit_orders.push(OrderAudit {
                    leg: 1,
                    symbol: LEG1.to_string(),
                    side: "BUY".to_string(),
                    order_type: "MARKET".to_string(),
                    quantity: qty1.clone(),
                    order_id: Some(o1.order_id),
                    status: "FILLED".to_string(),
                    error_message: None,
                    executed_qty: Some(exec1.to_string()),
                    avg_fill_price: avg1.map(|p| p.to_string()),
                    commission: comm_str,
                    commission_asset: asset_str,
                    filled_at_ms: Some(fill_time(&o1)),
                });

                // 2. PATA 2 (PASO 3): la cantidad sale EXCLUSIVAMENTE del BTC
                // realmente recibido en la pata 1 (`received`, ya neto de su
                // comisión real) — nunca de la cantidad teórica del scanner.
                // Floor a stepSize + filtros + liquidez del ETHBTC; si no queda
                // cantidad válida NO se envía nada y se recupera el BTC retenido.
                let filter_leg1 = self
                    .symbol_filters
                    .get(LEG1)
                    .cloned()
                    .unwrap_or_else(|| SymbolFilter::default_for(LEG1));
                let filter_leg2 = self
                    .symbol_filters
                    .get(LEG2)
                    .cloned()
                    .unwrap_or_else(|| SymbolFilter::default_for(LEG2));
                // BTC recuperable si la pata 2 (o su salida) falla: floor al
                // step de BTCUSDT — nunca se vende más del realmente recibido
                // (sería rechazado por saldo/LOT_SIZE).
                let rollback_btc = filter_leg1.normalize_quantity(received);
                let rollback_btc_str = rollback_btc.to_string();

                let qty2_teorico = qty2.clone();
                let qty2_real = match domain::cycle::compute_leg2_from_received(
                    received,
                    prices[1],
                    depth[1],
                    &filter_leg2,
                ) {
                    Ok(q) => q,
                    Err(err) => {
                        let error_debug = format!("{:?}", err);
                        let fail_msg = format!(
                            "⛔ PATA 2 NO EJECUTABLE tras fill real de Pata 1 (BTC recibido {}): {}. Recuperando BTC...",
                            received, error_debug
                        );
                        let failed_audit = OrderAudit {
                            leg: 2,
                            symbol: LEG2.to_string(),
                            side: "BUY".to_string(),
                            order_type: "MARKET".to_string(),
                            quantity: qty2_teorico,
                            order_id: None,
                            status: "SIZING_FAILED".to_string(),
                            error_message: Some(error_debug.clone()),
                            ..Default::default()
                        };
                        // PASO 5: pata 2 no ejecutable con BTC retenido de la
                        // pata 1 → estado explícito antes de la recuperación.
                        self.set_execution_state(
                            ExecutionState::Leg2Failed,
                            format!(
                                "pata 2 no ejecutable tras el fill real de la pata 1: {}",
                                error_debug
                            ),
                        );
                        self.perform_rollback(
                            &client,
                            2,
                            fail_msg,
                            failed_audit,
                            LEG1,
                            &rollback_btc_str,
                            error_debug,
                            &trigger_tag,
                            pf_before,
                            &mut commissions_total,
                            audit_orders,
                        )
                        .await;
                        return;
                    }
                };
                // A partir de aquí `qty2` es la cantidad PEDIDA real de la pata
                // 2 (sombrea la teórica para logs, orden y auditoría).
                let qty2 = qty2_real.to_string();
                self.conn_logs.push(format!(
                    "🧮 [2/3] PASO 3: BTC real recibido {} → ETH (teórico {}) → pedido real {}",
                    received, qty2_teorico, qty2
                ));

                self.conn_logs.push(format!(
                    "📡 [2/3] POST /api/v3/order (ETHBTC BUY {})...",
                    qty2
                ));
                let res2 = client
                    .place_order(LEG2, OrderSide::Buy, OrderType::Market, &qty2, None)
                    .await;
                // PASO 3: mismo protocolo que la pata 1 — se CONSULTA el estado
                // FINAL real (GET /api/v3/order) antes de decidir nada.
                let res2 = match res2 {
                    Ok(posted) => Ok(self.resolve_final_order_state(&client, LEG2, posted).await),
                    Err(e) => Err(e),
                };
                // A-1/PASO 3: executedQty FINAL = 0 → misma ruta que un error de
                // pata (rollback vende el BTC realmente recibido).
                let res2 = match res2 {
                    Ok(o2) if classify_fill(&o2.executed_qty, &o2.orig_qty) == FillClass::Zero => {
                        Err(format!(
                            "orden aceptada pero executedQty={} final (OrderID {})",
                            o2.executed_qty, o2.order_id
                        )
                        .into())
                    }
                    other => other,
                };
                match res2 {
                    Ok(o2) => {
                        let exec2 = o2.executed_qty.parse::<Decimal>().unwrap_or_default();
                        let orig2 = o2.orig_qty.parse::<Decimal>().unwrap_or_default();

                        // PASO 3: comisión REAL del fill (myTrades) — de aquí
                        // sale el ETH realmente recibido, que gobierna el
                        // registro, el rollback y la pata 3.
                        let commission2 =
                            self.fetch_fill_commission(&client, LEG2, o2.order_id).await;
                        accumulate_commission(&mut commissions_total, &commission2);
                        let avg2 = avg_fill_price(&o2);
                        let (comm_str2, asset_str2) = commission_fields(&commission2);
                        let received_eth = received_base_amount(exec2, &commission2, "ETH");

                        // PASO 3: fill PARCIAL → NO continuar a la pata 3
                        // (LEG2_PARTIAL); PASO 5 recupera con la lógica de
                        // rollback vendiendo el ETH realmente recibido.
                        if classify_fill(&o2.executed_qty, &o2.orig_qty) == FillClass::Partial {
                            self.executed_orders_count += 1;
                            let msg = format!(
                                "🛑 [2/3] FILL PARCIAL (LEG2_PARTIAL): ejecutado {} de {} (OrderID {}) | ETH recibido: {} | precio medio: {} | comisión: {}",
                                exec2,
                                orig2,
                                o2.order_id,
                                received_eth,
                                avg2.map(|p| p.to_string())
                                    .unwrap_or_else(|| "n/d".to_string()),
                                comm_str2
                                    .clone()
                                    .unwrap_or_else(|| "desconocida".to_string()),
                            );
                            self.push_log(msg.clone());

                            // PASO 5: fill parcial → estado explícito +
                            // recuperación con la lógica de rollback: se vende
                            // el ETH realmente recibido por USDT (ETHUSDT),
                            // floor/clamp contra el saldo REAL dentro del
                            // rollback.
                            let partial_audit = OrderAudit {
                                leg: 2,
                                symbol: LEG2.to_string(),
                                side: "BUY".to_string(),
                                order_type: "MARKET".to_string(),
                                quantity: qty2.clone(),
                                order_id: Some(o2.order_id),
                                status: "PARTIAL".to_string(),
                                error_message: Some(msg),
                                executed_qty: Some(exec2.to_string()),
                                avg_fill_price: avg2.map(|p| p.to_string()),
                                commission: comm_str2,
                                commission_asset: asset_str2,
                                filled_at_ms: Some(fill_time(&o2)),
                            };

                            let state = format!(
                                "LEG2_PARTIAL: ETH real {} de {} solicitados (OrderID {})",
                                received_eth, orig2, o2.order_id
                            );
                            self.set_execution_state(ExecutionState::Leg2Partial, state.clone());
                            self.perform_rollback(
                                &client,
                                2,
                                "🔁 RECUPERACIÓN PASO 5 (LEG2_PARTIAL): vendiendo el ETH realmente recibido por USDT para cerrar la posición...".to_string(),
                                partial_audit,
                                LEG3,
                                &received_eth.to_string(),
                                state,
                                &trigger_tag,
                                pf_before,
                                &mut commissions_total,
                                audit_orders,
                            )
                            .await;
                            return;
                        }

                        // A-1: slippage adverso > tolerancia → abortar y vender
                        // el ETH REALMENTE recibido (floor al step de ETHUSDT:
                        // vender lo teórico excedería el saldo si la comisión se
                        // cobró en ETH).
                        if let Some(detail) = self.check_fill_slippage(
                            2,
                            expected_prices[1],
                            &o2.cummulative_quote_qty,
                            &o2.executed_qty,
                            &o2.orig_qty,
                            true,
                        ) {
                            let filter_leg3 = self
                                .symbol_filters
                                .get(LEG3)
                                .cloned()
                                .unwrap_or_else(|| SymbolFilter::default_for(LEG3));
                            let rollback_eth_str =
                                filter_leg3.normalize_quantity(received_eth).to_string();
                            let fail_msg = format!(
                                "🛑 SLIPPAGE EN PATA 2 (ETHBTC): {}. Abortando ráfaga y activando Rollback...",
                                detail
                            );
                            let failed_audit = OrderAudit {
                                leg: 2,
                                symbol: LEG2.to_string(),
                                side: "BUY".to_string(),
                                order_type: "MARKET".to_string(),
                                quantity: qty2.clone(),
                                order_id: Some(o2.order_id),
                                status: "SLIPPAGE_BREACH".to_string(),
                                error_message: Some(detail.clone()),
                                executed_qty: Some(exec2.to_string()),
                                avg_fill_price: avg2.map(|p| p.to_string()),
                                ..Default::default()
                            };
                            // PASO 5: pata 2 rechazada (slippage) con ETH
                            // comprado → estado explícito antes de recuperar.
                            self.set_execution_state(
                                ExecutionState::Leg2Failed,
                                format!("SLIPPAGE_BREACH en la pata 2: {}", detail),
                            );
                            self.perform_rollback(
                                &client,
                                2,
                                fail_msg,
                                failed_audit,
                                LEG3,
                                &rollback_eth_str,
                                detail,
                                &trigger_tag,
                                pf_before,
                                &mut commissions_total,
                                audit_orders,
                            )
                            .await;
                            return;
                        }

                        // PASO 3: registrar todos los datos reales del fill.
                        self.conn_logs.push(format!(
                            "✅ [2/3] Orden ETHBTC OK | OrderID: {} | estado: {} | ejecutado: {} de {} | precio medio: {}",
                            o2.order_id,
                            o2.status,
                            exec2,
                            orig2,
                            avg2.map(|p| p.to_string())
                                .unwrap_or_else(|| "n/d".to_string()),
                        ));
                        match (&comm_str2, &asset_str2) {
                            (Some(c), Some(a)) => self.conn_logs.push(format!(
                                "💰 [2/3] Comisión REAL: {} {} (myTrades) | ETH realmente recibido: {}",
                                c, a, received_eth
                            )),
                            _ => self.conn_logs.push(
                                "⚠️ [2/3] Comisión REAL no disponible (myTrades) — registrada como desconocida."
                                    .to_string(),
                            ),
                        }
                        self.executed_orders_count += 1;

                        audit_orders.push(OrderAudit {
                            leg: 2,
                            symbol: LEG2.to_string(),
                            side: "BUY".to_string(),
                            order_type: "MARKET".to_string(),
                            quantity: qty2.clone(),
                            order_id: Some(o2.order_id),
                            status: "FILLED".to_string(),
                            error_message: None,
                            executed_qty: Some(exec2.to_string()),
                            avg_fill_price: avg2.map(|p| p.to_string()),
                            commission: comm_str2,
                            commission_asset: asset_str2,
                            filled_at_ms: Some(fill_time(&o2)),
                        });

                        // 3. PATA 3 (PASO 4): protección COMPLETA antes de
                        // enviar — saldo real, ticker fresco, liquidez, filtros
                        // y recálculo del resultado; la cantidad depende del
                        // ETH realmente recibido en la pata 2.
                        let filter_leg3 = self
                            .symbol_filters
                            .get(LEG3)
                            .cloned()
                            .unwrap_or_else(|| SymbolFilter::default_for(LEG3));
                        // ETH recuperable si la pata 3 no se envía o falla:
                        // floor al step de ETHUSDT (nunca más del realmente
                        // recibido — sería rechazado por saldo/LOT_SIZE).
                        let rollback_eth_str =
                            filter_leg3.normalize_quantity(received_eth).to_string();

                        let leg3 = match self
                            .revalidate_before_leg3(
                                received_eth,
                                &filter_leg3,
                                capital_base,
                                quote_spent1,
                            )
                            .await
                        {
                            Ok(v) => v,
                            Err(reason) => {
                                let error_debug = reason.clone();
                                let fail_msg = format!(
                                    "⛔ PATA 3 NO VÁLIDA antes de enviar: {}. Recuperando ETH real...",
                                    reason
                                );
                                let failed_audit = OrderAudit {
                                    leg: 3,
                                    symbol: LEG3.to_string(),
                                    side: "SELL".to_string(),
                                    order_type: "MARKET".to_string(),
                                    // cantidad teórica: no hubo pedido real.
                                    quantity: qty3.clone(),
                                    order_id: None,
                                    status: "VALIDATION_FAILED".to_string(),
                                    error_message: Some(error_debug.clone()),
                                    ..Default::default()
                                };
                                // PASO 5: pata 3 no válida con ETH retenido de
                                // la pata 2 → estado explícito antes de recuperar.
                                self.set_execution_state(
                                    ExecutionState::Leg3Failed,
                                    format!("pata 3 no válida antes de enviar: {}", reason),
                                );
                                self.perform_rollback(
                                    &client,
                                    3,
                                    fail_msg,
                                    failed_audit,
                                    LEG3,
                                    &rollback_eth_str,
                                    error_debug,
                                    &trigger_tag,
                                    pf_before,
                                    &mut commissions_total,
                                    audit_orders,
                                )
                                .await;
                                return;
                            }
                        };
                        // A partir de aquí `qty3` es la cantidad PEDIDA real
                        // (sombrea la teórica) y el precio de decisión de la
                        // pata 3 es su BID fresco — también la referencia con
                        // la que se medirá el slippage de este fill.
                        let qty3 = leg3.qty3.to_string();
                        expected_prices[2] = Some(leg3.bid);
                        self.conn_logs.push(format!(
                            "🧮 [3/3] PASO 4: ETH real recibido {} → venta {} a bid {} | NET real {:+.4} USDT ≥ umbral | saldo/ticker/liquidez/filtros OK",
                            received_eth, qty3, leg3.bid, leg3.real_net
                        ));

                        let target_symbol = if force_leg3_fail {
                            "ETHUSDT_FAIL"
                        } else {
                            LEG3
                        };

                        if force_leg3_fail {
                            self.conn_logs.push("🧪 [SIMULACIÓN FALLO PATA 3] Intentando orden con símbolo inválido 'ETHUSDT_FAIL'...".to_string());
                        } else {
                            self.conn_logs.push(format!(
                                "📡 [3/3] POST /api/v3/order (ETHUSDT SELL {})...",
                                qty3
                            ));
                        }

                        let res3 = client
                            .place_order(
                                target_symbol,
                                OrderSide::Sell,
                                OrderType::Market,
                                &qty3,
                                None,
                            )
                            .await;
                        // PASO 4: mismo protocolo — se CONSULTA el estado FINAL
                        // real (GET /api/v3/order) antes de decidir nada.
                        let res3 = match res3 {
                            Ok(posted) => Ok(self
                                .resolve_final_order_state(&client, target_symbol, posted)
                                .await),
                            Err(e) => Err(e),
                        };
                        // A-1/PASO 4: executedQty FINAL = 0 → misma ruta que el
                        // fallo de Pata 3 (rollback del ETH real).
                        let res3 = match res3 {
                            Ok(o3)
                                if classify_fill(&o3.executed_qty, &o3.orig_qty)
                                    == FillClass::Zero =>
                            {
                                Err(format!(
                                    "orden aceptada pero executedQty={} final (OrderID {})",
                                    o3.executed_qty, o3.order_id
                                )
                                .into())
                            }
                            other => other,
                        };
                        match res3 {
                            Ok(o3) => {
                                let exec3 = o3.executed_qty.parse::<Decimal>().unwrap_or_default();
                                let orig3 = o3.orig_qty.parse::<Decimal>().unwrap_or_default();

                                // PASO 4: comisión REAL del fill (myTrades) y
                                // USDT realmente recibido (quote del fill menos
                                // la comisión si se cobró en USDT).
                                let commission3 = self
                                    .fetch_fill_commission(&client, target_symbol, o3.order_id)
                                    .await;
                                accumulate_commission(&mut commissions_total, &commission3);
                                let avg3 = avg_fill_price(&o3);
                                let (comm_str3, asset_str3) = commission_fields(&commission3);
                                let quote3: Decimal = o3
                                    .cummulative_quote_qty
                                    .parse::<Decimal>()
                                    .unwrap_or_default();
                                let usdt_received = quote3
                                    - commission3
                                        .as_ref()
                                        .and_then(|sums| {
                                            sums.iter().find(|(_, a)| a == "USDT").map(|(v, _)| *v)
                                        })
                                        .unwrap_or(dec!(0.0));

                                // PASO 4/5: fill PARCIAL → NO declarar
                                // completado (LEG3_PARTIAL): queda ETH sin
                                // vender y PASO 5 recupera vendiéndolo.
                                if classify_fill(&o3.executed_qty, &o3.orig_qty)
                                    == FillClass::Partial
                                {
                                    self.executed_orders_count += 1;
                                    let msg = format!(
                                        "🛑 [3/3] FILL PARCIAL (LEG3_PARTIAL): ejecutado {} de {} (OrderID {}) | ETH sin vender: {} | precio medio: {} | comisión: {} | USDT recibido: {}",
                                        exec3,
                                        orig3,
                                        o3.order_id,
                                        (received_eth - exec3).max(dec!(0.0)),
                                        avg3.map(|p| p.to_string())
                                            .unwrap_or_else(|| "n/d".to_string()),
                                        comm_str3
                                            .clone()
                                            .unwrap_or_else(|| "desconocida".to_string()),
                                        usdt_received,
                                    );
                                    self.push_log(msg.clone());

                                    // PASO 5: estado explícito + recuperación
                                    // con la lógica de rollback: se vende el
                                    // ETH que QUEDA realmente sin vender
                                    // (floor/clamp contra el saldo REAL dentro
                                    // del rollback).
                                    let partial_audit = OrderAudit {
                                        leg: 3,
                                        symbol: LEG3.to_string(),
                                        side: "SELL".to_string(),
                                        order_type: "MARKET".to_string(),
                                        quantity: qty3.clone(),
                                        order_id: Some(o3.order_id),
                                        status: "PARTIAL".to_string(),
                                        error_message: Some(msg),
                                        executed_qty: Some(exec3.to_string()),
                                        avg_fill_price: avg3.map(|p| p.to_string()),
                                        commission: comm_str3,
                                        commission_asset: asset_str3,
                                        filled_at_ms: Some(fill_time(&o3)),
                                    };

                                    let state = format!(
                                        "LEG3_PARTIAL: vendido {} de {} (OrderID {}) — queda ETH sin vender; USDT recibido {}",
                                        exec3, orig3, o3.order_id, usdt_received
                                    );
                                    self.set_execution_state(
                                        ExecutionState::Leg3Partial,
                                        state.clone(),
                                    );
                                    self.perform_rollback(
                                        &client,
                                        3,
                                        "🔁 RECUPERACIÓN PASO 5 (LEG3_PARTIAL): vendiendo el ETH restante por USDT para cerrar la posición...".to_string(),
                                        partial_audit,
                                        LEG3,
                                        &(received_eth - exec3).max(dec!(0.0)).to_string(),
                                        state,
                                        &trigger_tag,
                                        pf_before,
                                        &mut commissions_total,
                                        audit_orders,
                                    )
                                    .await;
                                    return;
                                }

                                // A-1: la pata 3 cierra el ciclo: un slippage
                                // adverso ya está materializado, solo se constata
                                // (referencia = el BID fresco con que se decidió).
                                if let Some(detail) = self.check_fill_slippage(
                                    3,
                                    expected_prices[2],
                                    &o3.cummulative_quote_qty,
                                    &o3.executed_qty,
                                    &o3.orig_qty,
                                    false,
                                ) {
                                    self.conn_logs.push(format!(
                                        "⚠️ [Slippage] Ciclo COMPLETO con {}: pérdida materializada (sin rollback posible).",
                                        detail
                                    ));
                                }

                                // PASO 4: registrar todos los datos reales.
                                self.conn_logs.push(format!(
                                    "✅ [3/3] Orden ETHUSDT OK | OrderID: {} | estado: {} | ejecutado: {} de {} | precio medio: {}",
                                    o3.order_id,
                                    o3.status,
                                    exec3,
                                    orig3,
                                    avg3.map(|p| p.to_string())
                                        .unwrap_or_else(|| "n/d".to_string()),
                                ));
                                match (&comm_str3, &asset_str3) {
                                    (Some(c), Some(a)) => self.conn_logs.push(format!(
                                        "💰 [3/3] Comisión REAL: {} {} (myTrades) | USDT realmente recibido: {}",
                                        c, a, usdt_received
                                    )),
                                    _ => self.conn_logs.push(
                                        "⚠️ [3/3] Comisión REAL no disponible (myTrades) — registrada como desconocida."
                                            .to_string(),
                                    ),
                                }
                                self.executed_orders_count += 1;

                                audit_orders.push(OrderAudit {
                                    leg: 3,
                                    symbol: LEG3.to_string(),
                                    side: "SELL".to_string(),
                                    order_type: "MARKET".to_string(),
                                    quantity: qty3.clone(),
                                    order_id: Some(o3.order_id),
                                    status: "FILLED".to_string(),
                                    error_message: None,
                                    executed_qty: Some(exec3.to_string()),
                                    avg_fill_price: avg3.map(|p| p.to_string()),
                                    commission: comm_str3,
                                    commission_asset: asset_str3,
                                    filled_at_ms: Some(fill_time(&o3)),
                                });

                                self.logs.push(format!(
                                    "🎉 ¡RÁFAGA EJECUTADA VÍA {} EN BINANCE REAL/TESTNET!",
                                    trigger_tag
                                ));
                                self.refresh_state().await;
                                // A-5/PASO 6: portfolio_after + Δ de CARTERA
                                // (incluye dust BTC/ETH), misma base que antes.
                                let pf_after = self.portfolio_snapshot();
                                let post_total = pf_after.total;

                                // PASO 6: P&L REAL completo — por activo antes/
                                // después, comisión real acumulada y los tres
                                // resultados claramente separados (nunca
                                // mezclados). El resumen va a la auditoría; el
                                // historial recibe debajo el neto REAL.
                                let pnl_summary = self.log_real_pnl(
                                    pf_before,
                                    pf_after,
                                    &commissions_total,
                                    Some(exec_net),
                                    o1.cummulative_quote_qty.parse::<Decimal>().ok(),
                                    o3.cummulative_quote_qty.parse::<Decimal>().ok(),
                                );

                                // A-6: arbitrage_history.jsonl solo recibe ráfagas
                                // REALES, con los mismos números de cartera que el
                                // registro BurstCompleted de debajo.
                                let now_ms = Storage::get_timestamp_ms();
                                let _ = self.storage.save_record(&ArbitrageRecord {
                                    id: now_ms / 1000,
                                    timestamp_epoch_secs: now_ms / 1000,
                                    path_symbol: PATH_SYMBOL.to_string(),
                                    initial_amount: initial_cap,
                                    final_amount: post_total,
                                    net_profit: post_total - initial_cap,
                                });

                                // PASO 9 (§TUI): informe con las 3 filas
                                // REALES (auditorías) y resultado completado —
                                // antes de que la auditoría se lleve los datos.
                                self.finalize_execution_report(
                                    &audit_orders,
                                    "COMPLETADO — 3/3 fills con datos reales",
                                    &[],
                                );

                                self.log_audit_event(
                                    AuditEventType::BurstCompleted,
                                    PATH_SYMBOL,
                                    initial_cap,
                                    post_total,
                                    post_total - initial_cap,
                                    audit_orders,
                                    format!(
                                        "Ráfaga completada vía {} | {}",
                                        trigger_tag, pnl_summary
                                    ),
                                );
                                self.conn_logs.push("💾 AUDITORÍA: Ráfaga registrada exitosamente en audit_log.jsonl".to_string());
                                self.telegram.notify_burst_completed(
                                    &self.environment,
                                    PATH_SYMBOL,
                                    &format!("{:+.4}", post_total - initial_cap),
                                    &post_total.to_string(),
                                    &trigger_tag,
                                );
                                // PASO 5: las 3 patas completadas con fills
                                // reales → estado final no bloqueante.
                                self.set_execution_state(
                                    ExecutionState::ExecutionCompleted,
                                    format!(
                                        "3/3 fills OK — cartera {:.4} → {:.4} USDT",
                                        initial_cap, post_total
                                    ),
                                );
                            }
                            Err(e3) => {
                                let error_debug = format!("{:?}", e3);
                                let fail_msg = format!(
                                    "❌ FALLO EN PATA 3: {}. Activando Rollback...",
                                    error_debug
                                );
                                // PASO 5: pata 3 fallida con ETH retenido de la
                                // pata 2 → estado explícito antes de recuperar.
                                self.set_execution_state(
                                    ExecutionState::Leg3Failed,
                                    format!("fallo de la pata 3: {}", error_debug),
                                );
                                let failed_audit = OrderAudit {
                                    leg: 3,
                                    symbol: LEG3.to_string(),
                                    side: "SELL".to_string(),
                                    order_type: "MARKET".to_string(),
                                    quantity: qty3.clone(),
                                    order_id: None,
                                    status: "FAILED".to_string(),
                                    error_message: Some(error_debug.clone()),
                                    ..Default::default()
                                };
                                // PASO 4: se recupera el ETH REALMENTE recibido
                                // en la pata 2 (floor al step), no la cantidad
                                // teórica pedida.
                                self.perform_rollback(
                                    &client,
                                    3,
                                    fail_msg,
                                    failed_audit,
                                    LEG3,
                                    &rollback_eth_str,
                                    error_debug,
                                    &trigger_tag,
                                    pf_before,
                                    &mut commissions_total,
                                    audit_orders,
                                )
                                .await;
                            }
                        }
                    }
                    Err(e2) => {
                        let error_debug = format!("{:?}", e2);
                        let fail_msg = format!(
                            "❌ FALLO EN PATA 2 (ETHBTC): {}. Activando Rollback...",
                            error_debug
                        );
                        // PASO 5: pata 2 fallida con BTC retenido de la pata 1
                        // → estado explícito antes de recuperar.
                        self.set_execution_state(
                            ExecutionState::Leg2Failed,
                            format!("fallo de la pata 2: {}", error_debug),
                        );
                        let failed_audit = OrderAudit {
                            leg: 2,
                            symbol: LEG2.to_string(),
                            side: "BUY".to_string(),
                            order_type: "MARKET".to_string(),
                            quantity: qty2.clone(),
                            order_id: None,
                            status: "FAILED".to_string(),
                            error_message: Some(error_debug.clone()),
                            ..Default::default()
                        };
                        // PASO 3: se recupera el BTC REALMENTE recibido en la
                        // pata 1 (floor al step), no la cantidad teórica pedida.
                        self.perform_rollback(
                            &client,
                            2,
                            fail_msg,
                            failed_audit,
                            LEG1,
                            &rollback_btc_str,
                            error_debug,
                            &trigger_tag,
                            pf_before,
                            &mut commissions_total,
                            audit_orders,
                        )
                        .await;
                    }
                }
            }
            Err(e1) => {
                let msg = format!(
                    "❌ FALLO EN PATA 1 (BTCUSDT): {:?}. Sin posición tomada.",
                    e1
                );
                self.push_log(msg.clone());
                // PASO 5: sin posición tomada → LEG1_FAILED (no bloquea: no
                // hay activo que recuperar).
                self.set_execution_state(
                    ExecutionState::Leg1Failed,
                    format!("fallo de la pata 1 sin posición: {:?}", e1),
                );

                audit_orders.push(OrderAudit {
                    leg: 1,
                    symbol: LEG1.to_string(),
                    side: "BUY".to_string(),
                    order_type: "MARKET".to_string(),
                    quantity: qty1.clone(),
                    order_id: None,
                    status: "FAILED".to_string(),
                    error_message: Some(format!("{:?}", e1)),
                    ..Default::default()
                });

                // PASO 9 (§TUI): fallo sin posición — fila de la pata 1 con el
                // motivo real y las patas 2/3 como NO EJECUTADA.
                self.finalize_execution_report(
                    &audit_orders,
                    &format!("FALLO PATA 1 (sin posición tomada): {:?}", e1),
                    &[],
                );

                self.log_audit_event(
                    AuditEventType::FailedExecution,
                    PATH_SYMBOL,
                    initial_cap,
                    // A-5: sin fill el patrimonio no cambia → misma base en los
                    // dos extremos del registro (Δ declarado 0).
                    self.get_total_portfolio_value(),
                    dec!(0.0),
                    audit_orders,
                    format!("Fallo Pata 1 vía {}: {:?}", trigger_tag, e1),
                );
                self.conn_logs.push(
                    "💾 AUDITORÍA: Fallo en Pata 1 registrado en audit_log.jsonl".to_string(),
                );
            }
        }
    }

    /// PASO 2 (§LEG 1): tras enviar la orden se CONSULTA su estado final real
    /// (GET /api/v3/order, hasta 3 consultas con 250 ms de espera para estados
    /// no terminales). Si TODAS las consultas fallan se conserva la respuesta
    /// del POST con aviso en el log: no se inventa un estado que no se pudo
    /// verificar.
    async fn resolve_final_order_state(
        &mut self,
        client: &BinanceRestClient,
        symbol: &str,
        posted: OrderResponse,
    ) -> OrderResponse {
        let order_id = posted.order_id;
        let mut last: Option<OrderResponse> = None;
        for attempt in 1..=3u8 {
            match client.get_order(symbol, order_id).await {
                Ok(o) => {
                    // Estado terminal de Binance o ejecución completa en los
                    // totales (una MARKET es IOC: o llena o queda parcial).
                    let executed_full = match (
                        o.executed_qty.parse::<Decimal>(),
                        o.orig_qty.parse::<Decimal>(),
                    ) {
                        (Ok(e), Ok(orig)) => orig > dec!(0.0) && e >= orig,
                        _ => false,
                    };
                    let terminal = executed_full
                        || matches!(
                            o.status.as_str(),
                            "FILLED" | "CANCELED" | "EXPIRED" | "REJECTED"
                        );
                    last = Some(o);
                    if terminal || attempt == 3 {
                        break;
                    }
                }
                Err(e) => {
                    self.conn_logs.push(format!(
                        "⚠️ [consulta estado] intento {}/3 de GET /api/v3/order falló (OrderID {}): {}",
                        attempt, order_id, e
                    ));
                    if attempt == 3 {
                        break;
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        match last {
            Some(o) => o,
            None => {
                self.conn_logs.push(format!(
                    "⚠️ [consulta estado] sin respuesta de GET /api/v3/order (OrderID {}) — se decide con la respuesta del POST.",
                    order_id
                ));
                posted
            }
        }
    }

    /// PASO 2 (§Comisión real): lee de GET /api/v3/myTrades la comisión REAL de
    /// un fill, sumada por activo (p. ej. [0.000000011 BTC]). MyTrades puede
    /// tardar en indexar: se reintenta una vez a los 250 ms. `None` = no se
    /// pudo verificar → NO se inventa comisión (el caller la registra como
    /// desconocida y las cantidades reales se tratarán con cautela).
    async fn fetch_fill_commission(
        &mut self,
        client: &BinanceRestClient,
        symbol: &str,
        order_id: u64,
    ) -> Option<Vec<(Decimal, String)>> {
        for attempt in 1..=2u8 {
            match client.get_my_trades(symbol, order_id).await {
                Ok(fills) if !fills.is_empty() => {
                    let mut sums: Vec<(Decimal, String)> = Vec::new();
                    for fill in &fills {
                        let amount: Decimal = fill.commission.parse().unwrap_or_default();
                        match sums.iter_mut().find(|(_, a)| a == &fill.commission_asset) {
                            Some((total, _)) => *total += amount,
                            None => sums.push((amount, fill.commission_asset.clone())),
                        }
                    }
                    return Some(sums);
                }
                Ok(_) => {
                    if attempt < 2 {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        continue;
                    }
                    self.conn_logs.push(format!(
                        "⚠️ myTrades ({}) sin fills para OrderID {} — comisión real desconocida.",
                        symbol, order_id
                    ));
                }
                Err(e) => {
                    if attempt < 2 {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        continue;
                    }
                    self.conn_logs.push(format!(
                        "⚠️ myTrades ({}) falló para OrderID {} — comisión real desconocida: {}",
                        symbol, order_id, e
                    ));
                }
            }
        }
        None
    }

    /// A-1: mide el slippage real de un fill contra el precio esperado al hacer
    /// sizing (precio medio = `cummulativeQuoteQty / executedQty`) y lo registra
    /// en `conn_logs`. Devuelve `Some(detalle)` si el desvío **adverso** supera
    /// `max_slippage_tolerance` (0.005 = 0.5%); `None` si está dentro, si el
    /// fill es a favor del esperado o si no hay datos con qué medirlo (en cuyo
    /// caso deja constancia en el log en lugar de inventar una medición).
    fn check_fill_slippage(
        &mut self,
        leg: u8,
        expected: Option<Decimal>,
        cummulative_quote_qty: &str,
        executed_qty: &str,
        orig_qty: &str,
        is_buy: bool,
    ) -> Option<String> {
        let expected = match expected {
            Some(e) if e > dec!(0.0) => e,
            _ => {
                self.conn_logs.push(format!(
                    "⚠️ [Slippage] pata {}: sin precio esperado al sizing — fill NO medido.",
                    leg
                ));
                return None;
            }
        };

        // Ejecución parcial (executedQty < origQty): se avisa, no se inventa precio
        if let (Ok(exec), Ok(orig)) = (executed_qty.parse::<Decimal>(), orig_qty.parse::<Decimal>())
        {
            if exec < orig {
                self.conn_logs.push(format!(
                    "⚠️ [Fill] pata {}: ejecución PARCIAL ({} de {})",
                    leg, exec, orig
                ));
            }
        }

        let avg_price = match (
            cummulative_quote_qty.parse::<Decimal>(),
            executed_qty.parse::<Decimal>(),
        ) {
            (Ok(quote), Ok(qty)) if qty > dec!(0.0) => quote / qty,
            _ => {
                self.conn_logs.push(format!(
                    "⚠️ [Slippage] pata {}: fill no parseable (quote={} qty={}) — NO medido.",
                    leg, cummulative_quote_qty, executed_qty
                ));
                return None;
            }
        };

        let tolerance = self.risk.config.max_slippage_tolerance;
        let ratio = slippage_ratio(expected, avg_price, is_buy);
        if ratio > tolerance {
            let detail = format!(
                "slippage adverso {:.4}% > tolerancia {:.2}% (esperado {} → fill {})",
                ratio * dec!(100.0),
                tolerance * dec!(100.0),
                expected,
                avg_price
            );
            self.conn_logs
                .push(format!("🛑 [Slippage] pata {}: {}", leg, detail));
            Some(detail)
        } else {
            self.conn_logs.push(format!(
                "📉 [Slippage] pata {}: {:.4}% adverso (esperado {} → fill {}, límite {:.2}%) ✓",
                leg,
                ratio * dec!(100.0),
                expected,
                avg_price,
                tolerance * dec!(100.0)
            ));
            None
        }
    }

    /// PASO 9 (§TUI): abre el informe de una ejecución que acaba de empezar —
    /// incrementa `EXECUTION #N`, inicializa las filas y congela la cartera
    /// INICIAL. Se llama DESPUÉS de todos los guards y de la revalidación,
    /// justo antes de enviar la pata 1: un rechazo previo NO cuenta como
    /// ejecución (va a `reject_execution`).
    fn begin_execution_report(&mut self, trigger_tag: &str, initial_cap: Decimal, qty1: &str) {
        self.execution_counter += 1;
        self.execution_report = Some(ExecutionReport {
            n: self.execution_counter,
            legs: [
                LegRow {
                    state: "PENDIENTE".to_string(),
                    symbol: LEG1.to_string(),
                    requested: qty1.to_string(),
                    ..Default::default()
                },
                // La cantidad PEDIDA real de las patas 2/3 solo existe tras
                // los fills (PASO 3/4): el `finalize` las rellena desde las
                // auditorías — aquí no se muestra ningún número teórico.
                LegRow {
                    state: "NO INICIADA".to_string(),
                    symbol: LEG2.to_string(),
                    requested: "—".to_string(),
                    ..Default::default()
                },
                LegRow {
                    state: "NO INICIADA".to_string(),
                    symbol: LEG3.to_string(),
                    requested: "—".to_string(),
                    ..Default::default()
                },
            ],
            initial_portfolio: format!("{:.4}", initial_cap),
            outcome: format!("{} — EN CURSO", trigger_tag),
            ..Default::default()
        });
    }

    /// PASO 9 (§TUI): registra el MOTIVO EXACTO de un rechazo (sin enviar
    /// órdenes) más su marcador (comisión / slippage / breaker / cooldown /
    /// parada / modo). Sin informe previo crea uno con el contador actual
    /// (sin contar la ejecución) — las filas del último intento se conservan.
    fn reject_execution(&mut self, reason: &str) {
        if self.execution_report.is_none() {
            self.execution_report = Some(ExecutionReport {
                n: self.execution_counter,
                ..Default::default()
            });
        }
        if let Some(rep) = self.execution_report.as_mut() {
            rep.outcome = format!("RECHAZO SIN ÓRDENES: {}", reason);
            match rejection_flag(reason) {
                Some(flag) if !rep.flags.iter().any(|f| f == flag) => {
                    rep.flags.push(flag.to_string());
                }
                _ => {}
            }
        }
    }

    /// PASO 9 (§TUI): cierra el informe con las filas derivadas de las
    /// auditorías REALES de las 3 patas (parciales y slippage quedan como
    /// banderas) y el motivo final (completado / fallo / rollback).
    fn finalize_execution_report(
        &mut self,
        audits: &[OrderAudit],
        outcome: &str,
        extra_flags: &[&str],
    ) {
        if self.execution_report.is_none() {
            self.execution_report = Some(ExecutionReport {
                n: self.execution_counter,
                ..Default::default()
            });
        }
        // ETAPA 4 (§13): el cierre pertenece a un disparo AUTO solo si su
        // `begin_execution_report` abrió el punto de no retorno.
        let es_auto = self.auto_demote_pending;
        if let Some(rep) = self.execution_report.as_mut() {
            rep.legs = legs_from_audits(audits);
            // §13: estados explícitos del ciclo AUTO — COMPLETED/FAILED (los
            // disparos manuales conservan su redacción original).
            rep.outcome = if es_auto {
                let (estado, detalle) = if let Some(d) = outcome.strip_prefix("COMPLETADO — ") {
                    ("COMPLETED", d)
                } else {
                    ("FAILED", outcome)
                };
                format!("AUTO → {} — {}", estado, detalle)
            } else {
                outcome.to_string()
            };
            let mut flags: Vec<String> = extra_flags.iter().map(|s| s.to_string()).collect();
            for a in audits {
                if a.status == "PARTIAL" && !flags.iter().any(|f| f == "⚠️ PARCIAL") {
                    flags.push("⚠️ PARCIAL".to_string());
                }
                if a.status.contains("SLIPPAGE") && !flags.iter().any(|f| f == "🐌 SLIPPAGE") {
                    flags.push("🐌 SLIPPAGE".to_string());
                }
            }
            rep.flags = flags;
        }
        // §4/§10: una ejecución AUTO terminada (completada o fallida, con o
        // sin rollback) ⇒ el modo vuelve SOLO a OBSERVE — nunca una segunda
        // operación automática sin re-auditoría manual (`[P]` + `[A]`).
        if es_auto {
            self.auto_demote_pending = false;
            if self.mode == OperationMode::Auto {
                self.mode = OperationMode::Observe;
                self.push_log(
                    "🤖 AUTO → OBSERVE (§4): ejecución terminada — MAX_AUTO_EXECUTIONS=1; re-arma manual con '[P]' y '[A]' tras auditar."
                        .to_string(),
                );
            }
        }
    }

    /// PASO 6: transición de la máquina de estados de ejecución, con traza de
    /// cada cambio (`anterior → nuevo (motivo)`) en el log de conexión.
    fn set_execution_state(&mut self, state: ExecutionState, reason: String) {
        self.conn_logs.push(format!(
            "🔀 ESTADO: {} → {} ({})",
            self.execution_state.as_str(),
            state.as_str(),
            reason
        ));
        self.execution_state = state;
        self.state_reason = reason;
    }

    /// PASO 6: `portfolio_before`/`portfolio_after` por activo con los saldos
    /// REFRESCADOS (llamar tras `refresh_state`).
    fn portfolio_snapshot(&self) -> PortfolioSnapshot {
        PortfolioSnapshot {
            usdt: self.initial_amount,
            btc: self.btc_balance,
            eth: self.eth_balance,
            others_usd: self.other_balances_usd,
            total: self.get_total_portfolio_value(),
        }
    }

    /// PASO 6: traza el bloque de P&L REAL (antes/después por activo, comisión
    /// real, delta total = P&L final y — cuando el ciclo llegó a completarse —
    /// THEORETICAL vs EXECUTED vs REALIZED como números SEPARADOS, nunca
    /// mezclados) y devuelve el resumen para la auditoría.
    /// `raw_spent`/`raw_received` son los `cummulativeQuoteQty` de LEG 1/3.
    #[allow(clippy::too_many_arguments)]
    fn log_real_pnl(
        &mut self,
        before: PortfolioSnapshot,
        after: PortfolioSnapshot,
        commissions: &[(String, Decimal)],
        theoretical: Option<Decimal>,
        raw_spent: Option<Decimal>,
        raw_received: Option<Decimal>,
    ) -> String {
        let (btc_price, eth_price) = self.portfolio_prices();
        let (fees_usdt, fees_other) = commissions_in_usdt(commissions, btc_price, eth_price);

        self.conn_logs.push(format!(
            "📊 P&L REAL — antes:  USDT {:.8} | BTC {:.8} | ETH {:.6} | otros {:.4} | total {:.4}",
            before.usdt, before.btc, before.eth, before.others_usd, before.total
        ));
        self.conn_logs.push(format!(
            "📊 P&L REAL — después: USDT {:.8} | BTC {:.8} | ETH {:.6} | otros {:.4} | total {:.4}",
            after.usdt, after.btc, after.eth, after.others_usd, after.total
        ));

        let fee_line = if commissions.is_empty() {
            "📊 P&L REAL — comisión real: no consultada en esta ruta".to_string()
        } else {
            let mut line = format!("📊 P&L REAL — comisión real: ≈{:.8} USDT", fees_usdt);
            if !fees_other.is_empty() {
                let parts: Vec<String> = fees_other
                    .iter()
                    .map(|(a, v)| format!("{} {}", v, a))
                    .collect();
                line.push_str(&format!(" + sin convertir: {}", parts.join(", ")));
            }
            line
        };
        self.conn_logs.push(fee_line);

        let delta = after.total - before.total;
        self.conn_logs.push(format!(
            "📊 P&L REAL — DELTA TOTAL (P&L final): {:+.8} USDT",
            delta
        ));

        let theo_str = theoretical
            .map(|v| format!("{:+.4}", v))
            .unwrap_or_else(|| "n/a (ciclo abortado)".to_string());
        let exec_str = match (raw_spent, raw_received) {
            (Some(spent), Some(received)) => format!(
                "{:+.4}",
                executed_net_profit(spent, received, commissions, btc_price, eth_price)
            ),
            _ => "n/a (ciclo sin completar)".to_string(),
        };
        self.conn_logs.push(format!(
            "📊 THEORETICAL: {} | EXECUTED: {} | REALIZED: {:+.4} — números separados, no mezclados",
            theo_str, exec_str, delta
        ));

        // PASO 9 (§TUI): el panel muestra ESTOS números — misma única fuente
        // que las líneas 📊 de arriba y la auditoría (sin matemática duplicada).
        if let Some(rep) = self.execution_report.as_mut() {
            rep.final_portfolio = format!("{:.4}", after.total);
            rep.real_pnl = format!("{:+.8}", delta);
            rep.real_pnl_pct = if before.total > Decimal::ZERO {
                format!("{:+.3}%", delta / before.total * dec!(100.0))
            } else {
                "n/a".to_string()
            };
        }

        format!(
            "P&L PASO 6: THEO {} | EXEC {} | REALIZED {:+.4} | fees ≈{:.8} USDT",
            theo_str, exec_str, delta, fees_usdt
        )
    }

    /// Rollback de emergencia de una pata fallida: registra la orden fallida,
    /// vende la posición, refresca saldos y guarda la auditoría en audit_log.jsonl.
    /// Lógica compartida entre fallos de pata y fills parciales (PASO 5): vende
    /// como máximo el mínimo entre lo planificado (floor a step) y el saldo
    /// REAL libre del activo — consultado antes de enviar.
    /// `pf_before` es el snapshot POR ACTIVO pre-ráfaga (A-5/PASO 6): el Δ
    /// registrado mide el cambio real de cartera, incluyendo restos (dust).
    /// `commissions` acumula las comisiones reales de la ráfaga (incluida la
    /// de este propio rollback) para el bloque de P&L REAL del PASO 6.
    #[allow(clippy::too_many_arguments)]
    async fn perform_rollback(
        &mut self,
        client: &BinanceRestClient,
        leg: u8,
        fail_msg: String,
        failed_audit: OrderAudit,
        rollback_symbol: &str,
        rollback_qty: &str,
        error_debug: String,
        trigger_tag: &str,
        pf_before: PortfolioSnapshot,
        commissions: &mut Vec<(String, Decimal)>,
        mut audit_orders: Vec<OrderAudit>,
    ) {
        // PASO 9: se conserva el motivo exacto para el informe de la TUI.
        self.push_log(fail_msg.clone());

        self.risk.record_rollback();

        audit_orders.push(failed_audit);

        // PASO 5 (§Recuperación): estado explícito mientras se recupera. Si
        // el rollback no puede completarse, se queda aquí (bloqueante: la
        // posición real queda sin resolver).
        self.set_execution_state(
            ExecutionState::RollbackRequired,
            format!(
                "rollback de la pata {} en {} (en curso)",
                leg, rollback_symbol
            ),
        );

        // PASO 5: ANTES de vender, el sistema debe saber qué activo posee
        // REALMENTE el usuario → se reconsulta la cuenta y se vende como
        // máximo el mínimo entre lo planificado (floor a step) y el saldo
        // REAL libre del activo base (si la comisión se cobró en el base, la
        // cantidad teórica excedería el saldo y Binance rechazaría la orden).
        let filter = self
            .symbol_filters
            .get(rollback_symbol)
            .cloned()
            .unwrap_or_else(|| SymbolFilter::default_for(rollback_symbol));
        let planned =
            filter.normalize_quantity(rollback_qty.parse::<Decimal>().unwrap_or_default());
        let base_asset = match rollback_symbol {
            LEG1 => Some("BTC"),
            LEG3 => Some("ETH"),
            _ => None,
        };
        let mut sell_qty = planned;
        match base_asset {
            Some(asset) => match client.get_account_info().await {
                Ok(acct) => {
                    let free = acct
                        .balances
                        .iter()
                        .find(|b| b.asset == asset)
                        .and_then(|b| b.free.parse::<Decimal>().ok())
                        .unwrap_or_default();
                    sell_qty = rollback_sell_qty(planned, free, &filter);
                    self.conn_logs.push(format!(
                        "🏦 [Recuperación] saldo real {}: {} | planificado: {} → se venderá: {}",
                        asset, free, planned, sell_qty
                    ));
                }
                Err(e) => self.conn_logs.push(format!(
                    "⚠️ [Recuperación] saldo no verificable ({:?}): se intenta con lo planificado ({}) — Binance rechazará si excede.",
                    e, planned
                )),
            },
            None => self.conn_logs.push(format!(
                "⚠️ [Recuperación] base de {} no canónica: sin clamp de saldo (Binance rechazará si excede).",
                rollback_symbol
            )),
        }

        let sent_qty_str = sell_qty.to_string();
        if sell_qty <= dec!(0.0) {
            // PASO 5: no queda nada del activo por encima del stepSize → no
            // hay exposición que vender → recuperación sin orden.
            let asset_name = base_asset.unwrap_or("activo base");
            self.push_log(format!(
                "🛡️ ROLLBACK SIN EXPOSICIÓN: {} por debajo del stepSize — nada que vender.",
                asset_name
            ));
            self.set_execution_state(
                ExecutionState::RecoveryCompleted,
                format!(
                    "sin exposición en {} tras el fallo de la pata {}",
                    asset_name, leg
                ),
            );
        } else {
            match client
                .place_order(
                    rollback_symbol,
                    OrderSide::Sell,
                    OrderType::Market,
                    &sent_qty_str,
                    None,
                )
                .await
            {
                Ok(rb) => {
                    // PASO 5: datos REALES del fill del rollback — estado
                    // final, precio medio y comisión real vía myTrades.
                    let exec_rb: Decimal = rb.executed_qty.parse().unwrap_or_default();
                    let avg_rb = avg_fill_price(&rb);
                    let comm_rb = self
                        .fetch_fill_commission(client, rollback_symbol, rb.order_id)
                        .await;
                    let (comm_rb_str, asset_rb_str) = commission_fields(&comm_rb);
                    // PASO 6: la comisión REAL del rollback también cuenta.
                    accumulate_commission(commissions, &comm_rb);

                    let msg = format!(
                        "🛡️ ROLLBACK EXITOSO | {} SELL OK | OrderID: {} | ejecutado: {} | precio medio: {}",
                        rollback_symbol,
                        rb.order_id,
                        exec_rb,
                        avg_rb
                            .map(|p| p.to_string())
                            .unwrap_or_else(|| "n/d".to_string()),
                    );
                    self.push_log(msg);

                    self.executed_orders_count += 1;
                    self.rollback_count += 1;

                    audit_orders.push(OrderAudit {
                        leg: 4,
                        symbol: rollback_symbol.to_string(),
                        side: "SELL_ROLLBACK".to_string(),
                        order_type: "MARKET".to_string(),
                        quantity: sent_qty_str.clone(),
                        order_id: Some(rb.order_id),
                        status: "ROLLBACK_FILLED".to_string(),
                        error_message: None,
                        executed_qty: Some(rb.executed_qty.clone()),
                        avg_fill_price: avg_rb.map(|p| p.to_string()),
                        commission: comm_rb_str,
                        commission_asset: asset_rb_str,
                        filled_at_ms: Some(fill_time(&rb)),
                    });

                    self.set_execution_state(
                        ExecutionState::RecoveryCompleted,
                        format!(
                            "rollback de la pata {} completado ({} SELL {})",
                            leg, rollback_symbol, exec_rb
                        ),
                    );
                }
                Err(rb_err) => {
                    let msg = format!(
                        "💥 ERROR CRÍTICO EN ROLLBACK {}: {:?}",
                        rollback_symbol, rb_err
                    );
                    self.push_log(msg);
                    // PASO 5: el rollback NO pudo completarse → el estado
                    // queda en ROLLBACK_REQUIRED (bloqueante): posición real
                    // sin resolver, se requiere intervención manual.
                    self.state_reason = format!(
                        "rollback de la pata {} fallido ({:?}) — posición real sin resolver",
                        leg, rb_err
                    );
                }
            }
        }
        self.refresh_state().await;
        // A-5/PASO 6: portfolio_after + bloque de P&L REAL de la recuperación
        // (por activo, comisión real y delta). THEORETICAL/EXECUTED quedan como
        // n/a: el ciclo se abortó y solo existe el resultado REAL.
        let pf_after = self.portfolio_snapshot();
        let pnl_summary = self.log_real_pnl(pf_before, pf_after, commissions, None, None, None);

        // PASO 9 (§TUI): informe de la recuperación — filas REALES de las
        // patas, motivo exacto del fallo, estado final y banderas
        // (ROLLBACK siempre; PARCIAL/SLIPPAGE salen de los estados reales).
        self.finalize_execution_report(
            &audit_orders,
            &format!(
                "{} | estado final: {}",
                fail_msg,
                self.execution_state.as_str()
            ),
            &["↩️ ROLLBACK"],
        );

        self.log_audit_event(
            AuditEventType::EmergencyRollback,
            PATH_SYMBOL,
            pf_before.total,
            pf_after.total,
            pf_after.total - pf_before.total,
            audit_orders,
            format!(
                "Rollback Pata {} vía {}: {} | {}",
                leg, trigger_tag, error_debug, pnl_summary
            ),
        );
        self.conn_logs.push(format!(
            "💾 AUDITORÍA: Rollback Pata {} registrado en audit_log.jsonl",
            leg
        ));
    }
}

/// PASO 9 (§TUI): filas del panel EXECUTION derivadas de las auditorías
/// REALES de las 3 patas — una única fuente (`OrderAudit`), sin datos
/// inventados. Las patas sin auditoría quedan `NO EJECUTADA`; las auditorías
/// de la pata 4 (orden de rollback) se ignoran aquí (su hecho queda en la
/// bandera ↩️ ROLLBACK y en el motivo).
fn legs_from_audits(audits: &[OrderAudit]) -> [LegRow; 3] {
    let mut legs = [
        LegRow {
            state: "NO EJECUTADA".to_string(),
            symbol: LEG1.to_string(),
            ..Default::default()
        },
        LegRow {
            state: "NO EJECUTADA".to_string(),
            symbol: LEG2.to_string(),
            ..Default::default()
        },
        LegRow {
            state: "NO EJECUTADA".to_string(),
            symbol: LEG3.to_string(),
            ..Default::default()
        },
    ];
    for a in audits {
        let idx = match a.leg {
            1 => 0,
            2 => 1,
            3 => 2,
            _ => continue,
        };
        legs[idx] = LegRow {
            state: a.status.clone(),
            symbol: a.symbol.clone(),
            requested: a.quantity.clone(),
            executed: a.executed_qty.clone().unwrap_or_else(|| "—".to_string()),
            avg_fill: a.avg_fill_price.clone().unwrap_or_else(|| "—".to_string()),
            fee: match (&a.commission, &a.commission_asset) {
                (Some(c), Some(asset)) => format!("{} {}", c, asset),
                _ => "desconocida".to_string(),
            },
        };
    }
    legs
}

/// PASO 9 (§TUI): bandera de un rechazo a partir de su motivo exacto (se
/// comparan en minúsculas; el motivo siempre lleva el texto original).
fn rejection_flag(reason: &str) -> Option<&'static str> {
    let r = reason.to_lowercase();
    if r.contains("comisión") {
        Some("⛔ COMISIÓN")
    } else if r.contains("slippage") {
        Some("🐌 SLIPPAGE")
    } else if r.contains("circuit breaker") {
        Some("🛑 BREAKER")
    } else if r.contains("cooldown") {
        Some("⏳ COOLDOWN")
    } else if r.contains("emergencia") {
        Some("🚨 PARADA")
    } else if r.contains("modo") {
        Some("👁️ MODO OBSERVE")
    } else {
        None
    }
}

#[cfg(test)]
mod pnl_tests {
    use super::{accumulate_commission, commissions_in_usdt, executed_net_profit};
    use rust_decimal::Decimal;
    use rust_decimal_macros::dec;

    /// PASO 6: las comisiones reales se acumulan por activo (sumando las del
    /// mismo activo) y `None` no cambia nada.
    #[test]
    fn accumulates_commissions_per_asset() {
        let mut acc: Vec<(String, Decimal)> = Vec::new();
        accumulate_commission(&mut acc, &Some(vec![(dec!(0.00000011), "BTC".to_string())]));
        accumulate_commission(
            &mut acc,
            &Some(vec![
                (dec!(0.00000022), "BTC".to_string()),
                (dec!(0.01), "USDT".to_string()),
            ]),
        );
        accumulate_commission(&mut acc, &None);
        assert_eq!(
            acc,
            vec![
                ("BTC".to_string(), dec!(0.00000033)),
                ("USDT".to_string(), dec!(0.01)),
            ]
        );
    }

    /// PASO 6: conversión a USDT de las comisiones — USDT 1:1, BTC/ETH al
    /// precio de cierre; BNB (y precio ≤ 0) quedan SIN convertir.
    #[test]
    fn converts_known_commissions_to_usdt() {
        let comm = vec![
            ("USDT".to_string(), dec!(0.02)),
            ("BTC".to_string(), dec!(0.00000011)),
            ("ETH".to_string(), dec!(0.0002)),
            ("BNB".to_string(), dec!(0.00005)),
        ];
        let (total, other) = commissions_in_usdt(&comm, dec!(100000), dec!(2500));
        // 0.02 + 0.00000011×100000 (0.011) + 0.0002×2500 (0.5) = 0.531
        assert_eq!(total, dec!(0.531));
        assert_eq!(other, vec![("BNB".to_string(), dec!(0.00005))]);

        // Precio de cierre ≤ 0 → el activo no se convierte (cero no es precio).
        let (total, other) = commissions_in_usdt(
            &[("BTC".to_string(), dec!(0.00000011))],
            Decimal::ZERO,
            dec!(2500),
        );
        assert_eq!(total, Decimal::ZERO);
        assert_eq!(other, vec![("BTC".to_string(), dec!(0.00000011))]);
    }

    /// PASO 6: EXECUTED = entró − salió en los fills REALES − comisiones
    /// convertidas, con números de un ciclo de 13.93 USDT.
    #[test]
    fn computes_executed_net_from_real_fills() {
        let comm = vec![
            ("USDT".to_string(), dec!(0.0279)),
            ("BTC".to_string(), dec!(0.00000011)),
        ];
        // gastó 13.9175 en LEG 1, recibió 14.05 en LEG 3; fees = 0.0279 +
        // 0.00000011×100000 = 0.0389 → 14.05 − 13.9175 − 0.0389 = 0.0936
        let net = executed_net_profit(dec!(13.9175), dec!(14.05), &comm, dec!(100000), dec!(2500));
        assert_eq!(net, dec!(0.0936));

        // Sin comisiones, EXECUTED es simplemente la diferencia de quotes.
        let net = executed_net_profit(dec!(13.93), dec!(14.0), &[], dec!(100000), dec!(2500));
        assert_eq!(net, dec!(0.07));
    }
}

#[cfg(test)]
mod report_tests {
    use super::{legs_from_audits, rejection_flag};
    use storage::OrderAudit;

    fn audit(leg: u8, symbol: &str, status: &str) -> OrderAudit {
        OrderAudit {
            leg,
            symbol: symbol.to_string(),
            side: "BUY".to_string(),
            order_type: "MARKET".to_string(),
            quantity: "0.00021200".to_string(),
            status: status.to_string(),
            executed_qty: Some("0.00021200".to_string()),
            avg_fill_price: Some("104500.12345678".to_string()),
            commission: Some("0.00000002".to_string()),
            commission_asset: Some("BTC".to_string()),
            ..Default::default()
        }
    }

    /// PASO 9: las filas del panel salen de las auditorías REALES — cada pata
    /// con su estado/cantidades/fee, las no alcanzadas como NO EJECUTADA y la
    /// auditoría de la pata 4 (rollback) ignorada (no pisa ninguna pata).
    #[test]
    fn legs_from_audits_maps_real_rows() {
        let audits = vec![
            audit(1, "BTCUSDT", "FILLED"),
            audit(3, "ETHUSDT", "PARTIAL"),
            audit(4, "BTCUSDT", "ROLLBACK_FILLED"),
        ];
        let legs = legs_from_audits(&audits);

        assert_eq!(legs[0].state, "FILLED");
        assert_eq!(legs[0].symbol, "BTCUSDT");
        assert_eq!(legs[0].requested, "0.00021200");
        assert_eq!(legs[0].executed, "0.00021200");
        assert_eq!(legs[0].avg_fill, "104500.12345678");
        assert_eq!(legs[0].fee, "0.00000002 BTC");

        // Pata 2 nunca llegó a enviarse (la 4 del rollback no la toca).
        assert_eq!(legs[1].state, "NO EJECUTADA");
        assert_eq!(legs[1].symbol, "ETHBTC");
        assert!(legs[1].executed.is_empty());

        assert_eq!(legs[2].state, "PARTIAL");
        assert_eq!(legs[2].symbol, "ETHUSDT");
    }

    /// PASO 9: banderas por motivo exacto — comisión, slippage, breaker,
    /// cooldown, parada de emergencia y modo; sin marcador → sin bandera.
    #[test]
    fn rejection_flag_classifies_exact_reasons() {
        assert_eq!(
            rejection_flag("comisión — TRADING_TAKER_FEE_RATE difiere"),
            Some("⛔ COMISIÓN")
        );
        assert_eq!(
            rejection_flag("peor caso con slippage -0.01 USDT < 0 (SLIPPAGE_TOO_HIGH)"),
            Some("🐌 SLIPPAGE")
        );
        assert_eq!(
            rejection_flag("Circuit Breaker activo por pérdidas acumuladas"),
            Some("🛑 BREAKER")
        );
        assert_eq!(
            rejection_flag("Cooldown activo por 8s más"),
            Some("⏳ COOLDOWN")
        );
        assert_eq!(
            rejection_flag("PARADA DE EMERGENCIA ACTIVA"),
            Some("🚨 PARADA")
        );
        assert_eq!(
            rejection_flag("'T': MODO OBSERVE (solo análisis)"),
            Some("👁️ MODO OBSERVE")
        );
        assert_eq!(rejection_flag("precios incompletos"), None);
    }
}

#[cfg(test)]
mod fill_class_tests {
    use super::{FillClass, classify_fill};

    /// PASO 10 (ítem 7): executedQty final = 0 (o no parseable) → FALLA: la
    /// orden aceptada sin fill no cuenta como posición tomada y la ráfaga
    /// entra en la ruta de error/rollback en lugar de continuar.
    #[test]
    fn executed_qty_zero_is_failure_not_a_fill() {
        assert_eq!(classify_fill("0", "0.00023"), FillClass::Zero);
        assert_eq!(classify_fill("0.00000000", "0.00023"), FillClass::Zero);
        assert_eq!(classify_fill("-0.0001", "0.00023"), FillClass::Zero);
        // no parseable → sin ejecución (no se inventa un fill)
        assert_eq!(classify_fill("no-numero", "0.00023"), FillClass::Zero);
        assert_eq!(classify_fill("", ""), FillClass::Zero);
    }

    /// PASO 10 (ítem 6): 0 < ejecutado < solicitado → PARTIAL: se detiene la
    /// ráfaga (LEGn_PARTIAL) en lugar de continuar con números teóricos,
    /// con cantidades de un ciclo real de 13.93 USDT.
    #[test]
    fn partial_fill_stops_the_burst() {
        assert_eq!(classify_fill("0.00013", "0.00023"), FillClass::Partial);
        assert_eq!(classify_fill("0.0064", "0.0068"), FillClass::Partial);
        assert_eq!(classify_fill("0.0001", "1.0"), FillClass::Partial);

        // ejecutado == solicitado → completo
        assert_eq!(classify_fill("0.00023", "0.00023"), FillClass::Full);
        // sobre-ejecución (no debería darse) → por completo, nunca parcial
        assert_eq!(classify_fill("0.00024", "0.00023"), FillClass::Full);
        // orig no parseable → sin comparación posible → no se inventa parcial
        assert_eq!(classify_fill("0.00023", "n/a"), FillClass::Full);
    }
}

#[cfg(test)]
mod rollback_qty_tests {
    use super::rollback_sell_qty;
    use domain::rules::SymbolFilter;
    use rust_decimal::Decimal;
    use rust_decimal_macros::dec;

    /// PASO 10 (ítem 12): el rollback NUNCA vende más del saldo REAL libre
    /// (flooreado a stepSize) — con el saldo real por debajo de lo
    /// planificado se vende solo lo real; por debajo del step, nada
    /// (ROLLBACK SIN EXPOSICIÓN).
    #[test]
    fn never_sells_more_than_real_balance() {
        let f = SymbolFilter::default_for("ETHUSDT"); // step 0.0001
        // planificado 0.0068 pero solo hay 0.0064935 reales → 0.0064 (floor)
        assert_eq!(
            rollback_sell_qty(dec!(0.0068), dec!(0.0064935), &f),
            dec!(0.0064)
        );
        // saldo por debajo del stepSize → 0 → sin exposición, sin orden
        assert_eq!(
            rollback_sell_qty(dec!(0.0068), dec!(0.00005), &f),
            Decimal::ZERO
        );
        assert_eq!(
            rollback_sell_qty(dec!(0.0068), Decimal::ZERO, &f),
            Decimal::ZERO
        );
    }

    /// PASO 10 (ítem 12): con saldo REAL de sobra se vende EXACTAMENTE lo
    /// planificado, siempre flooreado hacia abajo al stepSize (nunca se
    /// redondea hacia arriba a más de la posición tomada).
    #[test]
    fn sells_exactly_the_planned_floor_when_balance_is_enough() {
        let f = SymbolFilter::default_for("ETHUSDT"); // step 0.0001
        assert_eq!(
            rollback_sell_qty(dec!(0.0064935), dec!(1.5), &f),
            dec!(0.0064)
        );
        // cantidad planificada no múltiplo del step → floor, nunca hacia arriba
        assert_eq!(
            rollback_sell_qty(dec!(0.00657), dec!(1.5), &f),
            dec!(0.0065)
        );
        // planificada ya flooreada → idempotente
        assert_eq!(rollback_sell_qty(dec!(0.0064), dec!(1.5), &f), dec!(0.0064));
    }
}

#[cfg(test)]
pub(crate) mod preflight_tests {
    //! PASO 10 (ítems 2-5 y 14-16): guards + revalidación previa a la pata 1
    //! de `execute_protected_burst`, HERMÉTICOS (sin Binance ni red). El App
    //! se construye a mano (sin `App::new`, que tocaría credenciales/red) con
    //! `rest_client = None`: ningún caso puede enviar órdenes y todo rechazo
    //! debe quedar en `execution_report.outcome` sin contar una ejecución.

    use super::*;
    use crate::app::OperationMode;
    use config::Config;
    use domain::ticker::MarketTicker;
    use engine::startup::create_engine_from_config;
    use logger::Logger;
    use strategy::strategy::Strategy;

    /// App de prueba: motor Mock local, sin cliente REST y con el capital
    /// exacto de las pruebas (13.93 USDT). `pub(crate)` — también la usan los
    /// tests herméticos de AUTO (ETAPA 4 §16) fuera de este módulo.
    pub(crate) fn app_under_test() -> App {
        let mut config = Config::default();
        config.trading.environment = "mock".to_string();
        let engine =
            create_engine_from_config(config, Logger::new(), Storage::new(), Strategy::default())
                .expect("motor Mock hermético");
        let mut symbol_filters = std::collections::HashMap::new();
        for sym in [LEG1, LEG2, LEG3] {
            symbol_filters.insert(sym.to_string(), SymbolFilter::default_for(sym));
        }
        App {
            engine,
            path: domain::path::default_path().expect("triángulo canónico"),
            initial_amount: dec!(13.93),
            session_start_capital: dec!(13.93),
            risk: risk::RiskManager::new(risk::risk::RiskConfig::default(), dec!(13.93)),
            cycle_count: 0,
            ticker_count: 0,
            mode: OperationMode::Manual,
            execution_counter: 0,
            execution_report: None,
            should_quit: false,
            accumulated_profit: Decimal::ZERO,
            executed_orders_count: 0,
            rollback_count: 0,
            auto_trigger_count: 0,
            auto_session_executions: 0,
            auto_attempted_scan_ms: None,
            auto_demote_pending: false,
            ticker_prices: std::array::from_fn(|_| "0.00".to_string()),
            ticker_qtys: std::array::from_fn(|_| "0.00".to_string()),
            ticker_store: domain::ticker::TickerStore::default(),
            ticker_max_age_ms: 5000,
            candidates: Vec::new(),
            scan_report: domain::ranking::ScanReport::default(),
            last_scan_ms: 0,
            ws_subscribed_streams: 0,
            logs: Vec::new(),
            conn_logs: Vec::new(),
            ws_status: "TEST".to_string(),
            environment: "mock".to_string(),
            rest_client: None,
            taker_fee_rate: dec!(0.001),
            min_profit_threshold: dec!(0.005),
            commission_block: None,
            emergency_stop: false,
            execution_state: ExecutionState::Idle,
            state_reason: String::new(),
            storage: Storage::new(),
            btc_balance: Decimal::ZERO,
            eth_balance: Decimal::ZERO,
            other_balances_usd: Decimal::ZERO,
            symbol_filters,
            show_report_modal: false,
            telegram: telegram::TelegramNotifier::from_env(),
        }
    }

    /// BookTicker de prueba con marca de recepción retroactiva `age_ms`.
    /// `pub(crate)` — reutilizado por los tests de AUTO (ETAPA 4 §16).
    pub(crate) fn ticker(
        symbol: &str,
        bid: Decimal,
        ask: Decimal,
        bid_qty: Decimal,
        ask_qty: Decimal,
        age_ms: u64,
    ) -> MarketTicker {
        MarketTicker {
            symbol: symbol.to_string(),
            bid_price: bid,
            bid_qty,
            ask_price: ask,
            ask_qty,
            received_at_ms: common::time::now_ms().saturating_sub(age_ms),
        }
    }

    /// Triángulo fresco con precios de mercado reales (BTC 60000, ETH 2010).
    /// `bid3` manda la rentabilidad; `leg2_age_ms` permite simular STALE.
    /// `pub(crate)` — reutilizado por los tests de AUTO (ETAPA 4 §16).
    pub(crate) fn insert_tickers(app: &mut App, bid3: Decimal, leg2_age_ms: u64) {
        app.ticker_store.update(ticker(
            LEG1,
            dec!(59999.0),
            dec!(60000.0),
            dec!(1.0),
            dec!(1.0),
            0,
        ));
        app.ticker_store.update(ticker(
            LEG2,
            dec!(0.0333),
            dec!(0.0334),
            dec!(10.0),
            dec!(10.0),
            leg2_age_ms,
        ));
        app.ticker_store.update(ticker(
            LEG3,
            bid3,
            bid3 + dec!(1.0),
            dec!(10.0),
            dec!(10.0),
            0,
        ));
    }

    /// Ejecuta el burst y devuelve el MOTIVO registrado (sin enviar órdenes:
    /// el cliente REST es None en todos los casos).
    async fn reject_reason(app: &mut App) -> String {
        app.execute_protected_burst(false, false).await;
        app.execution_report
            .as_ref()
            .expect("rechazo siempre deja informe")
            .outcome
            .clone()
    }

    /// PASO 10 (ítem 2): comisión discrepante → bloqueo ANTES de cualquier
    /// orden (tampoco se cuenta como ejecución).
    #[tokio::test]
    async fn commission_discrepancy_blocks_before_any_order() {
        let mut app = app_under_test();
        app.commission_block = Some("TRADING_TAKER_FEE_RATE (0.001) ≠ real (0.00075)".to_string());
        let reason = reject_reason(&mut app).await;
        assert!(reason.contains("RECHAZO SIN ÓRDENES"), "{reason}");
        assert!(reason.contains("comisión"), "{reason}");
        assert!(
            app.logs
                .iter()
                .any(|l| l.contains("EJECUCIÓN BLOQUEADA (comisión)"))
        );
        assert_eq!(app.execution_counter, 0, "un rechazo no es una ejecución");
    }

    /// PASO 10 (ítem 3): la revalidación rechaza un ticker STALE en
    /// cualquier pata (aquí ETHBTC con 60s > 5s máximos).
    #[tokio::test]
    async fn revalidation_rejects_stale_ticker() {
        let mut app = app_under_test();
        insert_tickers(&mut app, dec!(2200.0), 60_000);
        let reason = reject_reason(&mut app).await;
        assert!(reason.contains("STALE_TICKER"), "{reason}");
        assert!(reason.contains(LEG2), "{reason}");
        assert_eq!(app.execution_counter, 0);
    }

    /// PASO 10 (ítem 4): hay precios pero el NETO ejecutable no supera el
    /// umbral (0.005 = 0.5%) → rechazo PROFIT_BELOW_THRESHOLD.
    #[tokio::test]
    async fn revalidation_rejects_profit_below_threshold() {
        let mut app = app_under_test();
        // ETHUSDT bid 2000 → venta ≈ 13.39 USDT frente a 13.80 gastados
        insert_tickers(&mut app, dec!(2000.0), 0);
        let reason = reject_reason(&mut app).await;
        assert!(reason.contains("PROFIT_BELOW_THRESHOLD"), "{reason}");
        assert_eq!(app.execution_counter, 0);
    }

    /// PASO 10 (ítem 5): sin USDT disponible no hay ciclo que evaluar
    /// (saldo insuficiente = 0), pese a tener tickers válidos.
    #[tokio::test]
    async fn revalidation_rejects_zero_balance() {
        let mut app = app_under_test();
        insert_tickers(&mut app, dec!(2200.0), 0);
        app.initial_amount = Decimal::ZERO;
        let reason = reject_reason(&mut app).await;
        assert!(reason.contains("saldo USDT disponible = 0"), "{reason}");
        assert_eq!(app.execution_counter, 0);
    }

    /// PASO 10 (ítem 14): doble trigger — con una posición sin resolver
    /// (fill parcial de la pata 1) el segundo disparo queda bloqueado y no
    /// llega ni a registrar actividad de riesgo.
    #[tokio::test]
    async fn double_trigger_blocked_while_position_unresolved() {
        let mut app = app_under_test();
        insert_tickers(&mut app, dec!(2200.0), 0);
        app.execution_state = ExecutionState::Leg1Partial;
        app.state_reason = "fill parcial 0.00013 de 0.00023".to_string();
        let reason = reject_reason(&mut app).await;
        assert!(reason.contains("estado LEG1_PARTIAL"), "{reason}");
        assert_eq!(app.execution_counter, 0);
        assert_eq!(
            app.risk.last_auto_burst_timestamp_ms, 0,
            "no llegó a dispararse ninguna ráfaga"
        );
    }

    /// PASO 10 (ítem 15): circuit breaker activo → ninguna orden.
    #[tokio::test]
    async fn circuit_breaker_blocks_burst() {
        let mut app = app_under_test();
        insert_tickers(&mut app, dec!(2200.0), 0);
        app.risk.circuit_breaker_triggered = true;
        let reason = reject_reason(&mut app).await;
        assert!(reason.contains("Circuit Breaker"), "{reason}");
        assert_eq!(app.execution_counter, 0);
    }

    /// PASO 10 (ítem 16): cooldown activo tras un rollback → bloqueado.
    #[tokio::test]
    async fn cooldown_after_rollback_blocks_burst() {
        let mut app = app_under_test();
        insert_tickers(&mut app, dec!(2200.0), 0);
        app.risk.record_rollback();
        let reason = reject_reason(&mut app).await;
        assert!(reason.contains("Cooldown activo"), "{reason}");
        assert_eq!(app.execution_counter, 0);
    }

    /// PASO 10: con TODO válido la revalidación PASA (se ve en los logs) y
    /// aún así no se envía nada sin cliente REST — el informe deja constancia
    /// y el contador de ejecuciones no avanza.
    #[tokio::test]
    async fn valid_revalidation_still_sends_nothing_without_rest_client() {
        let mut app = app_under_test();
        insert_tickers(&mut app, dec!(2200.0), 0);
        let reason = reject_reason(&mut app).await;
        assert!(
            app.conn_logs
                .iter()
                .any(|l| l.contains("Beneficio EJECUTABLE")),
            "con precios rentables la revalidación debía pasar: {:?}",
            app.conn_logs
        );
        assert!(reason.contains("cliente REST no configurado"), "{reason}");
        assert_eq!(app.execution_counter, 0);
    }
}

/// ETAPA 4 (§16 #10, #11, #14): cierre de una ejecución AUTO — etiquetas §13
/// (COMPLETED/FAILED), democión a OBSERVE (§4/§10) y P&L REAL. Hermético:
/// sin red y sin escribir archivos de auditoría (`log_real_pnl` solo rellena
/// el informe y las líneas 📊 en memoria).
#[cfg(test)]
mod auto_finalize_tests {
    use super::preflight_tests::app_under_test;
    use super::*;
    use crate::app::OperationMode;
    use rust_decimal::Decimal;
    use rust_decimal_macros::dec;

    /// §16 #10: ejecución AUTO COMPLETADA → etiqueta COMPLETED y el modo
    /// vuelve SOLO a OBSERVE (MAX_AUTO_EXECUTIONS = 1, §4).
    #[test]
    fn t10_auto_vuelve_a_observe_tras_ejecucion() {
        let mut app = app_under_test();
        app.mode = OperationMode::Auto;
        app.auto_demote_pending = true; // su begin abrió el punto de no retorno
        app.execution_counter = 7;
        app.finalize_execution_report(&[], "COMPLETADO — 3/3 fills con datos reales", &[]);
        let rep = app.execution_report.as_ref().unwrap();
        assert_eq!(rep.outcome, "AUTO → COMPLETED — 3/3 fills con datos reales");
        assert_eq!(rep.n, 7);
        assert_eq!(
            app.mode,
            OperationMode::Observe,
            "§4: vuelve solo a OBSERVE"
        );
        assert!(!app.auto_demote_pending, "flag consumido");
        assert!(
            app.logs.iter().any(|l| l.contains("AUTO → OBSERVE")),
            "{:?}",
            app.logs
        );
    }

    /// §16 #11: fallo en AUTO → etiqueta FAILED y también vuelve a OBSERVE
    /// (§10: nunca una segunda operación automática tras un fallo).
    #[test]
    fn t11_auto_vuelve_a_observe_tras_fallo() {
        let mut app = app_under_test();
        app.mode = OperationMode::Auto;
        app.auto_demote_pending = true;
        app.finalize_execution_report(
            &[],
            "FALLO PATA 1 (sin posición tomada): orden rechazada",
            &[],
        );
        let rep = app.execution_report.as_ref().unwrap();
        assert_eq!(
            rep.outcome,
            "AUTO → FAILED — FALLO PATA 1 (sin posición tomada): orden rechazada"
        );
        assert_eq!(app.mode, OperationMode::Observe, "§10: vuelve a OBSERVE");
        assert!(!app.auto_demote_pending);
    }

    /// §16 #14: el P&L de AUTO es REAL (Δ de cartera), no teórico — el mismo
    /// `log_real_pnl` de MANUAL rellena el informe y separa
    /// THEORETICAL/EXECUTED/REALIZED (§15).
    #[test]
    fn t14_auto_genera_real_pnl() {
        let mut app = app_under_test();
        app.mode = OperationMode::Auto;
        app.execution_report = Some(ExecutionReport {
            n: 1,
            ..Default::default()
        });
        let before = PortfolioSnapshot {
            usdt: dec!(13.93),
            btc: Decimal::ZERO,
            eth: Decimal::ZERO,
            others_usd: Decimal::ZERO,
            total: dec!(13.93),
        };
        let after = PortfolioSnapshot {
            usdt: dec!(14.05),
            btc: Decimal::ZERO,
            eth: Decimal::ZERO,
            others_usd: Decimal::ZERO,
            total: dec!(14.05),
        };
        app.log_real_pnl(before, after, &[], None, None, None);
        let rep = app.execution_report.as_ref().unwrap();
        assert_eq!(rep.real_pnl, "+0.12000000", "Δ real = 14.05 − 13.93");
        assert_eq!(rep.final_portfolio, "14.0500");
        assert!(rep.real_pnl_pct.starts_with('+'), "{}", rep.real_pnl_pct);
        assert!(
            app.conn_logs
                .iter()
                .any(|l| l.contains("P&L REAL — DELTA TOTAL"))
        );
        assert!(app.conn_logs.iter().any(|l| l.contains("REALIZED")));
    }
}
