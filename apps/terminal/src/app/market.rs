use domain::path::{LEG1, LEG2, LEG3};
use engine::startup::EngineInstance;
use exchange::OrderBookTicker;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use storage::AuditEventType;

use super::App;

/// ETAPA 4 (§14): única ruta que el pipeline protegido sabe ejecutar — la del
/// triángulo canónico de `domain::path` (`TriangleCandidate::route()` →
/// test de discovery: `"USDT→BTC→ETH→USDT"`). Cualquier otra ruta del
/// ranking (incluida la inversa) jamás dispara AUTO.
const AUTO_CANONICAL_ROUTE: &str = "USDT→BTC→ETH→USDT";

impl App {
    pub fn get_total_portfolio_value(&self) -> Decimal {
        let (btc_price, eth_price) = self.portfolio_prices();
        let total = domain::portfolio::total_value(
            self.initial_amount,
            self.btc_balance,
            self.eth_balance,
            self.other_balances_usd,
            btc_price,
            eth_price,
        );
        if total > dec!(0.0) {
            total
        } else {
            self.initial_amount
        }
    }

    /// Refresca el estado local con Binance: filtros de mercado + saldos reales.
    /// Siempre se invocan juntos, así que se encapsulan en un solo punto.
    pub async fn refresh_state(&mut self) {
        self.sync_exchange_filters().await;
        self.fetch_real_balances().await;
    }

    /// Descarga exchangeInfo **completo** (§2) y actualiza: filtros operativos
    /// reales (stepSize, minQty, minNotional) + descubrimiento de triángulos.
    pub async fn sync_exchange_filters(&mut self) {
        if let Some(ref client) = self.rest_client {
            self.conn_logs.push(
                "🔍 Obteniendo exchangeInfo completo (filtros + mercados) desde Binance REST API..."
                    .to_string(),
            );
            match client.fetch_exchange_info().await {
                Ok(symbols) => {
                    // §2: mercados con status/base/quote reales para el descubridor.
                    let markets: Vec<domain::discovery::MarketInfo> =
                        symbols.iter().map(|s| s.to_market_info()).collect();

                    // Solo los símbolos TRADING dejan filtro operativo; si un
                    // símbolo canónico desapareciera, `compute_cycle_sizes`
                    // cae a `SymbolFilter::default_for` (no se rompe nada).
                    let mut con_filtros = 0usize;
                    for si in &symbols {
                        if si.is_trading() {
                            self.symbol_filters
                                .insert(si.symbol.clone(), si.to_symbol_filter());
                            con_filtros += 1;
                        }
                    }

                    // §DESCUBRIR: triángulos candidatos (solo evaluación, §21:
                    // aquí NO se ejecutan órdenes sobre ellos).
                    use domain::discovery::DirectionStatus;
                    let candidates = domain::discovery::discover_triangles(
                        &markets,
                        domain::discovery::QUOTE_ASSET,
                    );
                    let soportados = candidates
                        .iter()
                        .filter(|c| c.status == DirectionStatus::Supported)
                        .count();
                    let inversos = candidates.len() - soportados;
                    self.candidates = candidates;

                    // Un solo mensaje resumen: con exchangeInfo completo, un
                    // log por símbolo inundaría la consola (~1600 líneas).
                    self.conn_logs.push(format!(
                        "⚙️ exchangeInfo: {} símbolos ({} TRADING con filtros) | 🔭 Triángulos: {} descubiertos ({} soportados, {} UNSUPPORTED_DIRECTION)",
                        symbols.len(),
                        con_filtros,
                        self.candidates.len(),
                        soportados,
                        inversos
                    ));
                    // Detalle de las patas canónicas (compatibilidad con los
                    // logs previos de la primera etapa).
                    for sym in [LEG1, LEG2, LEG3] {
                        if let Some(sf) = self.symbol_filters.get(sym) {
                            self.conn_logs.push(format!(
                                "⚙️ Filtro Binance {}: stepSize={}, minQty={}, minNotional={}",
                                sf.symbol, sf.step_size, sf.min_qty, sf.min_notional
                            ));
                        }
                    }
                }
                Err(e) => {
                    self.conn_logs.push(format!(
                        "⚠️ No se pudieron consultar filtros de Binance (usando defaults): {:?}",
                        e
                    ));
                }
            }
        }
    }

    pub async fn fetch_real_balances(&mut self) {
        if self.rest_client.is_none() {
            let warn_msg =
                "⚠️ No se pueden consultar saldos: Cliente REST no configurado (Modo Mock)."
                    .to_string();
            self.push_log(warn_msg);
            return;
        }
        if let Some(ref client) = self.rest_client {
            self.conn_logs
                .push("🔍 Consultando saldos reales en Binance...".to_string());
            match client.get_account_info().await {
                Ok(account) => {
                    // PASO 0 (§Comisión): bloqueo DURO, no un warning. La
                    // comisión real (takerCommission, basis points) debe
                    // coincidir con TRADING_TAKER_FEE_RATE; si diverge, la
                    // ejecución LIVE queda bloqueada (lo consulta
                    // execute_protected_burst), el motivo se registra en log
                    // y se muestra en la cabecera de la TUI.
                    let real_fee = Decimal::from(account.taker_commission) / dec!(10000);
                    match commission_block_reason(real_fee, self.taker_fee_rate) {
                        Some(reason) => {
                            self.commission_block = Some(reason.clone());
                            tracing::warn!(
                                reason = %reason,
                                "PASO 0: ejecución LIVE bloqueada por comisión"
                            );
                            self.push_log(format!(
                                "🛑 EJECUCIÓN LIVE BLOQUEADA (comisión): {}",
                                reason
                            ));
                            // ETAPA 4 (§2): si esto ocurre estando en AUTO, el
                            // modo baja A OBSERVE con el motivo exacto (AUTO =
                            // BLOQUEADO, nunca "a medias").
                            if matches!(self.mode, super::OperationMode::Auto) {
                                self.mode = super::OperationMode::Observe;
                                self.push_log(format!(
                                    "⛔ AUTO = BLOQUEADO (comisión) → OBSERVE (§2): {}",
                                    reason
                                ));
                            }
                        }
                        None => {
                            if self.commission_block.is_some() {
                                self.push_log(format!(
                                    "✅ Comisión verificada: real = configurada = {:.4}% — ejecución LIVE desbloqueada.",
                                    real_fee * dec!(100)
                                ));
                            }
                            self.commission_block = None;
                        }
                    }

                    let mut usdt_free = dec!(0.0);
                    let mut btc_free = dec!(0.0);
                    let mut eth_free = dec!(0.0);
                    let mut other_usd = dec!(0.0);

                    for b in &account.balances {
                        let free_qty: Decimal = b.free.parse().unwrap_or_default();
                        match b.asset.as_str() {
                            "USDT" => usdt_free = free_qty,
                            "BTC" => btc_free = free_qty,
                            "ETH" => eth_free = free_qty,
                            "USDC" => other_usd += free_qty,
                            "XRP" => other_usd += free_qty * dec!(1.49),
                            _ => {}
                        }
                    }

                    self.btc_balance = btc_free;
                    self.eth_balance = eth_free;
                    self.other_balances_usd = other_usd;

                    let (btc_price, eth_price) = self.portfolio_prices();
                    let total_est = domain::portfolio::total_value(
                        usdt_free, btc_free, eth_free, other_usd, btc_price, eth_price,
                    );

                    if total_est > dec!(0.0) {
                        if self.session_start_capital == dec!(0.0) {
                            self.session_start_capital = total_est;
                            // PASO 0: el baseline del RiskManager pasa al USDT
                            // REAL recién sincronizado — un seed de configuración
                            // desfasado (p. ej. fallback 500 USDT o un .env
                            // antiguo) disparaba un falso Circuit Breaker al
                            // arrancar. Se alinea con lo que check_circuit_breaker
                            // evalúa después (self.initial_amount = usdt_free).
                            self.risk.session_start_capital = usdt_free;
                            self.risk.peak_capital = usdt_free;
                        }
                        self.initial_amount = usdt_free;
                        self.accumulated_profit = total_est - self.session_start_capital;
                    } else {
                        let warn_msg = "⚠️ Saldo Spot en Binance Mainnet es 0.00 USDT. Transfiere saldo a tu billetera Spot para operar en LIVE.".to_string();
                        self.push_log(warn_msg);
                    }

                    self.check_circuit_breaker();

                    let msg = format!(
                        "💰 Saldos Reales -> Total Est: {:.2} USD (USDT Líq: {:.2}) | BTC: {:.8} | ETH: {:.6}",
                        total_est, usdt_free, btc_free, eth_free
                    );
                    self.push_log(msg);

                    self.log_audit_event(
                        AuditEventType::BalanceSync,
                        "USDT-BTC-ETH",
                        total_est,
                        total_est,
                        dec!(0.0),
                        vec![],
                        format!(
                            "Saldos actualizados: TotalEst={:.2}, USDT={:.2}, BTC={}, ETH={}",
                            total_est, usdt_free, btc_free, eth_free
                        ),
                    );
                }
                Err(e) => {
                    let err_msg =
                        format!("⚠️ Error al consultar saldos reales en Binance: {:?}", e);
                    self.push_log(err_msg);
                }
            }
        }
    }

    /// SEGUNDA ETAPA §7-§17 (Paso 5): evalúa y rankea TODOS los triángulos
    /// candidatos con el motor existente (`domain::ranking::scan` →
    /// `domain::evaluate::evaluate_candidate`). SOLO evaluación: aquí NO se
    /// ejecuta ninguna orden (§21). Throttle de 1 s (§18) para no re-evaluar
    /// por cada ticker recibido.
    pub fn refresh_scan(&mut self) {
        // Modo Mock (sin exchangeInfo): no hay candidatos que evaluar.
        if self.candidates.is_empty() {
            return;
        }
        let now = common::time::now_ms();
        if now.saturating_sub(self.last_scan_ms) < super::SCAN_INTERVAL_MS {
            return;
        }
        self.last_scan_ms = now;

        let report = {
            let params = domain::evaluate::EvalParams {
                initial_amount: self.initial_amount,
                taker_fee_rate: self.taker_fee_rate,
                min_profit_threshold: self.min_profit_threshold,
                max_slippage_tolerance: self.risk.config.max_slippage_tolerance,
                ticker_max_age_ms: self.ticker_max_age_ms,
                now_ms: now,
                filters: &self.symbol_filters,
            };
            domain::ranking::scan(
                &self.candidates,
                &self.ticker_store,
                &params,
                super::SCAN_TOP_N,
            )
        };
        self.scan_report = report;
    }

    pub async fn on_ticker_received(
        &mut self,
        ticker: OrderBookTicker,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let symbol_str = ticker.symbol.as_str().to_uppercase();

        // SEGUNDA ETAPA §6: almacén general de TODOS los símbolos suscritos
        // con marca de frescura (permite rechazar STALE_TICKER/INVALID_TICKER
        // por símbolo antes de evaluar cualquier triángulo).
        self.ticker_store.update(domain::ticker::MarketTicker {
            symbol: symbol_str.clone(),
            bid_price: ticker.bid_price.value(),
            bid_qty: ticker.bid_quantity.value(),
            ask_price: ticker.ask_price.value(),
            ask_qty: ticker.ask_quantity.value(),
            received_at_ms: common::time::now_ms(),
        });

        // SEGUNDA ETAPA Paso 5: evaluación y ranking de candidatos (§7-§17,
        // con throttle). Independiente del estado del motor y de que las
        // patas canónicas estén listas: es solo descubrimiento, sin órdenes (§21).
        self.refresh_scan();

        // BTCUSDT/ETHBTC son patas de COMPRA (notional a ask). ETHUSDT es la pata de
        // VENTA: se almacena el BID porque el notional de una venta se valida con el
        // precio al que realmente se vende (bug C-1: se usaba el ask).
        let price_str = if symbol_str == LEG3 {
            ticker.bid_price.value().to_string()
        } else {
            ticker.ask_price.value().to_string()
        };
        // A-2: además del precio, la cantidad del MISMO lado de la operación
        // (askQty para las compras, bidQty para la venta) para poder comprobar
        // que la orden cabe en el nivel superior del libro.
        let qty_str = if symbol_str == LEG3 {
            ticker.bid_quantity.value().to_string()
        } else {
            ticker.ask_quantity.value().to_string()
        };

        // Salud del consumidor (el "WS stats" del log mide el productor)
        self.ticker_count += 1;
        if self.ticker_count.is_multiple_of(1000) {
            tracing::info!(
                "TUI stats: tickers procesados={} (ciclos={})",
                self.ticker_count,
                self.cycle_count
            );
        }

        match symbol_str.as_str() {
            LEG1 => {
                self.ticker_prices[0] = price_str;
                self.ticker_qtys[0] = qty_str;
            }
            LEG2 => {
                self.ticker_prices[1] = price_str;
                self.ticker_qtys[1] = qty_str;
            }
            LEG3 => {
                self.ticker_prices[2] = price_str;
                self.ticker_qtys[2] = qty_str;
            }
            _ => {}
        }

        match &mut self.engine {
            EngineInstance::Testnet(e) => {
                let _ = e.update_ticker(ticker);
            }
            EngineInstance::Mock(e) => {
                let _ = e.update_ticker(ticker);
            }
        }

        if self
            .ticker_prices
            .iter()
            .any(|p| p == "0.00" || p.is_empty())
        {
            return Ok(());
        }

        // ETAPA 4 (§1/§5/§8): trigger automático — solo en AUTO y SIEMPRE vía
        // el pipeline protegido existente (con su revalidación Stage 3); el
        // disparo lo decide el RANKING (#1 EXECUTABLE), no el motor Mock. El
        // escaneo/observación no depende de esto (refresh_scan es anterior e
        // incondicional).
        if self.mode.can_auto() {
            self.cycle_count += 1;
            self.maybe_auto_trigger().await;
        }

        Ok(())
    }

    /// ETAPA 4 (§1, §5, §6, §12, §14): trigger automático. Reutiliza
    /// EXACTAMENTE el pipeline protegido de Stage 3 —
    /// `execute_protected_burst(false, true)` con TODA su revalidación previa
    /// (§8: AUTO no se salta ningún gate y aquí NO existe ninguna ruta de
    /// orden paralela).
    ///
    /// Condiciones, en orden:
    /// 1. §4: no superar `MAX_AUTO_EXECUTIONS` por activación;
    /// 2. §5: un solo intento por snapshot de escaneo (dedup del candidato);
    /// 3. §2: comisión discrepante → AUTO = BLOQUEADO → OBSERVE con el motivo
    ///    exacto (sin intento);
    /// 4. §11: breaker activo → OBSERVE (sin intento);
    /// 5. §12: cooldown/debounce activos → se sigue observando (sin intento);
    /// 6. §14: `#1` del ranking debe existir, ser EXECUTABLE y ser la ruta
    ///    canónica (el pipeline protegido SOLO ejecuta ese triángulo; el
    ///    resto, incluida la inversa, jamás se dispara);
    /// 7. si todo OK → log `AUTO → REVALIDANDO` y
    ///    `execute_protected_burst(false, true)`.
    async fn maybe_auto_trigger(&mut self) {
        // 0. Solo en AUTO (doble candado con el caller `if self.mode.can_auto()`).
        if !self.mode.can_auto() {
            return;
        }

        // 1. §4: límite de ejecuciones por activación.
        if self.auto_session_executions >= super::MAX_AUTO_EXECUTIONS {
            return;
        }

        // 2. §5: dedup — con ESTE snapshot de escaneo ya se evaluó.
        if self.auto_attempted_scan_ms == Some(self.last_scan_ms) {
            return;
        }
        self.auto_attempted_scan_ms = Some(self.last_scan_ms);

        // 3. §2: discrepancia de comisión ⇒ AUTO = BLOQUEADO ⇒ OBSERVE.
        if let Some(reason) = self.commission_block.clone() {
            self.mode = super::OperationMode::Observe;
            self.push_log(format!(
                "⛔ AUTO = BLOQUEADO (comisión) → OBSERVE: {}",
                reason
            ));
            return;
        }

        // 4. §11: breaker ⇒ OBSERVE (aquí de forma defensiva; el breaker ya
        // fuerza OBSERVE por su cuenta al dispararse).
        if self.risk.circuit_breaker_triggered {
            self.mode = super::OperationMode::Observe;
            self.push_log("🛑 AUTO → OBSERVE: circuit breaker activo (§11).".to_string());
            return;
        }

        // 5. §12: cooldown (rollback) o debounce (ráfaga) activos → sin
        // intento; se sigue observando hasta que venzan.
        if self.risk.is_in_cooldown().0 {
            return;
        }

        // 6. §14: #1 del ranking — debe ser EXECUTABLE y nuestra ruta.
        let Some((ruta, neto)) = self
            .scan_report
            .ranked
            .first()
            .filter(|t| t.rank == 1 && t.opp.is_executable() && t.opp.route == AUTO_CANONICAL_ROUTE)
            .map(|t| (t.opp.route.clone(), t.opp.net_profit))
        else {
            return;
        };

        // §6/§13: estado visible ANTES de revalidar (AUTO → REVALIDANDO).
        self.push_log(format!(
            "🤖 AUTO → REVALIDANDO (§6): #1 '{}' | neto ≈ {} USDT — revalidación Stage 3 antes de LEG1",
            ruta,
            neto.map(|n| format!("{:+.4}", n)).unwrap_or_else(|| "n/d".into())
        ));

        // 7. §1/§8: el MISMO pipeline protegido que usa MANUAL.
        self.execute_protected_burst(false, true).await;

        // §13: un rechazo de gate (SIN órdenes) queda como AUTO → BLOCKED;
        // los intentos que llegaron a ejecutar ya se cerraron solos en
        // `finalize_execution_report` como AUTO → COMPLETED/FAILED.
        if let Some(rep) = self.execution_report.as_mut()
            && rep.outcome.starts_with("RECHAZO SIN ÓRDENES")
            && !rep.outcome.starts_with("AUTO → BLOCKED")
        {
            rep.outcome = format!("AUTO → BLOCKED — {}", rep.outcome);
        }

        // §12: debounce — tras cada intento (ejecutado o rechazado) no se
        // vuelve a intentar hasta `auto_burst_cooldown_secs`; el dedup por
        // snapshot (paso 2) evita además repetir el mismo candidato.
        self.risk.record_auto_burst();
    }
}

/// PASO 0 (§Comisión): devuelve `Some(motivo)` si la comisión REAL de la
/// cuenta (`takerCommission`, convertida de basis points a ratio) difiere de
/// `TRADING_TAKER_FEE_RATE`. Mientras haya discrepancia la ejecución LIVE
/// queda bloqueada (no basta con emitir un warning). La tolerancia de 1e-6
/// solo absorbe ruido de representación decimal, no diferencias reales
/// (0.0750% vs 0.1000% = 0.00025 → bloquea).
pub(crate) fn commission_block_reason(real_fee: Decimal, config_fee: Decimal) -> Option<String> {
    if (real_fee - config_fee).abs() > dec!(0.000001) {
        Some(format!(
            "takerCommission real = {:.4}% ≠ TRADING_TAKER_FEE_RATE = {:.4}%",
            real_fee * dec!(100),
            config_fee * dec!(100),
        ))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::commission_block_reason;
    use rust_decimal_macros::dec;

    #[test]
    fn comision_real_igual_a_configurada_no_bloquea() {
        // Real 10 bps = 0.1000% y TRADING_TAKER_FEE_RATE=0.001 = 0.1000% → OK
        assert!(commission_block_reason(dec!(0.001), dec!(0.001)).is_none());
    }

    #[test]
    fn comision_discrepante_bloquea_con_motivo() {
        // Configurada 0.0750% vs real 0.1000% → bloqueo con motivo legible
        let motivo = commission_block_reason(dec!(0.001), dec!(0.00075))
            .expect("la discrepancia debe bloquear la ejecución LIVE");
        assert!(motivo.contains("0.1000%"), "motivo: {motivo}");
        assert!(motivo.contains("0.0750%"), "motivo: {motivo}");
    }

    #[test]
    fn tolerancia_de_redondeo_no_dispara_bloqueo_falso() {
        // Ruido de representación (≤ 1e-6) → sin bloqueo
        assert!(commission_block_reason(dec!(0.0010000005), dec!(0.001)).is_none());
        // Diferencia real (0.00101 − 0.001 = 1e-5 > 1e-6) → bloquea
        assert!(commission_block_reason(dec!(0.00101), dec!(0.001)).is_some());
    }
}

/// ETAPA 4 (§16): tests herméticos del trigger automático — SIN Binance ni
/// red: App construida a mano con `rest_client = None`, de modo que ningún
/// caso puede enviar órdenes reales. Cubre los ítems 1-9, 12, 13 y 15 de §16
/// (el cierre COMPLETED/FAILED/REAL P&L está en `burst::auto_finalize_tests`).
#[cfg(test)]
mod auto_tests {
    use super::*;
    use crate::app::OperationMode;
    use crate::app::burst::preflight_tests::{app_under_test, insert_tickers};
    use domain::evaluate::{OpportunityCandidate, OpportunityStatus};
    use domain::ranking::RankedOpportunity;
    use rust_decimal_macros::dec;

    /// Outcome actual del informe (o "SIN INFORME" si no hubo intento).
    fn outcome(app: &App) -> String {
        app.execution_report
            .as_ref()
            .map(|r| r.outcome.clone())
            .unwrap_or_else(|| "SIN INFORME".to_string())
    }

    /// Entrada TOP-1 del ranking como la dejaría Stage 2.
    fn top1(route: &str, status: OpportunityStatus) -> RankedOpportunity {
        RankedOpportunity {
            rank: 1,
            opp: OpportunityCandidate {
                route: route.to_string(),
                quote_asset: "USDT".to_string(),
                asset_a: "BTC".to_string(),
                asset_b: "ETH".to_string(),
                symbol_leg1: LEG1.to_string(),
                symbol_leg2: LEG2.to_string(),
                symbol_leg3: LEG3.to_string(),
                status,
                reason: None,
                failed_leg: None,
                initial_amount: dec!(13.93),
                final_amount: None,
                net_profit: Some(dec!(0.10)),
                profit_percent: Some(dec!(0.7)),
                worst_net_profit: Some(dec!(0.05)),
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
                liquidity_ok: Some(true),
            },
        }
    }

    /// App en AUTO, tickers frescos rentables (bid3=2200 supera el umbral en
    /// la revalidación — caso ya probado por los preflight tests) y ranking
    /// canónico #1 EXECUTABLE recién escaneado (snapshot 1_000).
    fn app_auto_ejecutable() -> App {
        let mut app = app_under_test();
        app.mode = OperationMode::Auto;
        insert_tickers(&mut app, dec!(2200.0), 0);
        app.last_scan_ms = 1_000;
        app.scan_report.ranked = vec![top1(AUTO_CANONICAL_ROUTE, OpportunityStatus::Executable)];
        app
    }

    /// §16 #1: #1 EXECUTABLE canónico → AUTO dispara, revalida y la
    /// revalidación APRUEBA el neto (solo el cliente REST corta después).
    #[tokio::test]
    async fn t01_auto_dispara_top1_ejecutable() {
        let mut app = app_auto_ejecutable();
        app.maybe_auto_trigger().await;
        assert!(
            app.conn_logs
                .iter()
                .any(|l| l.contains("AUTO → REVALIDANDO")),
            "debía pasar a REVALIDANDO: {:?}",
            app.conn_logs
        );
        assert!(
            app.conn_logs
                .iter()
                .any(|l| l.contains("Beneficio EJECUTABLE")),
            "la revalidación debía aprobar el neto ≥ umbral: {:?}",
            app.conn_logs
        );
        let out = outcome(&app);
        assert!(out.contains("cliente REST no configurado"), "{out}");
        // §6: rechazo sin órdenes → sigue en AUTO observando; sin ejecución.
        assert_eq!(app.mode, OperationMode::Auto);
        assert_eq!(app.execution_counter, 0);
        assert_eq!(app.auto_session_executions, 0);
    }

    /// §16 #2: #1 REJECTED → ni intento (solo se disparan EXECUTABLE).
    #[tokio::test]
    async fn t02_auto_no_dispara_top1_rejected() {
        let mut app = app_auto_ejecutable();
        let mut rej = top1(AUTO_CANONICAL_ROUTE, OpportunityStatus::Rejected);
        rej.opp.reason = Some("PROFIT_BELOW_THRESHOLD");
        app.scan_report.ranked = vec![rej];
        app.maybe_auto_trigger().await;
        assert!(
            app.execution_report.is_none(),
            "sin intento: {}",
            outcome(&app)
        );
        assert!(
            !app.conn_logs
                .iter()
                .any(|l| l.contains("AUTO → REVALIDANDO"))
        );
        assert_eq!(
            app.auto_attempted_scan_ms,
            Some(1_000),
            "sí evaluó este snapshot"
        );
    }

    /// §16 #3: comisión discrepante → AUTO = BLOQUEADO → OBSERVE con el
    /// motivo exacto y SIN intento (§2).
    #[tokio::test]
    async fn t03_auto_no_dispara_con_comision_discrepante() {
        let mut app = app_auto_ejecutable();
        app.commission_block =
            Some("takerCommission real = 0.0750% ≠ TRADING_TAKER_FEE_RATE = 0.1000%".to_string());
        app.maybe_auto_trigger().await;
        assert_eq!(app.mode, OperationMode::Observe, "§2: → OBSERVE");
        assert!(app.execution_report.is_none(), "sin intento");
        assert!(
            app.logs
                .iter()
                .any(|l| l.contains("AUTO = BLOQUEADO (comisión) → OBSERVE")
                    && l.contains("0.0750%")),
            "motivo exacto registrado: {:?}",
            app.logs
        );
    }

    /// §16 #4: ticker stale (ETHBTC 60s > 5s) → la revalidación corta con
    /// NINGUNA orden (§6: rechazo registrado y sigue observando).
    #[tokio::test]
    async fn t04_auto_no_ejecuta_si_ticker_stale() {
        let mut app = app_auto_ejecutable();
        insert_tickers(&mut app, dec!(2200.0), 60_000); // pata 2 vieja
        app.maybe_auto_trigger().await;
        let out = outcome(&app);
        assert!(out.contains("RECHAZO SIN ÓRDENES"), "{out}");
        assert!(out.contains("STALE_TICKER") && out.contains(LEG2), "{out}");
        assert_eq!(app.execution_counter, 0, "ninguna orden");
        assert_eq!(app.mode, OperationMode::Auto, "§6: sigue observando");
    }

    /// §16 #5: breaker activo → sin intento y AUTO → OBSERVE (§11).
    #[tokio::test]
    async fn t05_auto_no_dispara_con_breaker() {
        let mut app = app_auto_ejecutable();
        app.risk.circuit_breaker_triggered = true;
        app.maybe_auto_trigger().await;
        assert_eq!(app.mode, OperationMode::Observe, "§11: → OBSERVE");
        assert!(app.execution_report.is_none(), "sin intento");
        assert!(
            app.logs
                .iter()
                .any(|l| l.contains("AUTO → OBSERVE: circuit breaker"))
        );
    }

    /// §16 #6: cooldown/debounce activo → sin intento; se sigue observando.
    #[tokio::test]
    async fn t06_auto_no_dispara_durante_cooldown() {
        let mut app = app_auto_ejecutable();
        app.risk.record_auto_burst(); // debounce de ráfaga armado (5 s por defecto)
        app.maybe_auto_trigger().await;
        assert!(app.execution_report.is_none(), "sin intento en cooldown");
        assert!(
            !app.conn_logs
                .iter()
                .any(|l| l.contains("AUTO → REVALIDANDO"))
        );
        assert_eq!(app.mode, OperationMode::Auto, "§6: sigue observando");
    }

    /// §16 #7: (a) sesión de AUTO agotada → no dispara; (b) mismo snapshot de
    /// escaneo → UN solo intento (dedup §5): no se repite el candidato.
    #[tokio::test]
    async fn t07_auto_no_permite_doble_ejecucion() {
        // (a) MAX_AUTO_EXECUTIONS agotado en esta activación:
        let mut app = app_auto_ejecutable();
        app.auto_session_executions = crate::app::MAX_AUTO_EXECUTIONS;
        app.maybe_auto_trigger().await;
        assert!(
            app.execution_report.is_none(),
            "sesión agotada → sin intento"
        );

        // (b) dos evaluaciones del MISMO snapshot = un solo intento:
        let mut app2 = app_auto_ejecutable();
        app2.maybe_auto_trigger().await;
        app2.maybe_auto_trigger().await;
        let intentos = app2
            .conn_logs
            .iter()
            .filter(|l| l.contains("AUTO → REVALIDANDO"))
            .count();
        assert_eq!(intentos, 1, "un solo intento por snapshot");
    }

    /// §16 #8: la ruta inversa USDT→ETH→BTC→USDT jamás se dispara (el
    /// pipeline protegido solo ejecuta la canónica; no hay ruta paralela).
    #[tokio::test]
    async fn t08_auto_no_ejecuta_direccion_inversa() {
        let mut app = app_auto_ejecutable();
        app.scan_report.ranked = vec![top1("USDT→ETH→BTC→USDT", OpportunityStatus::Executable)];
        app.maybe_auto_trigger().await;
        assert!(
            app.execution_report.is_none(),
            "sin intento: {}",
            outcome(&app)
        );
        assert!(
            !app.conn_logs
                .iter()
                .any(|l| l.contains("AUTO → REVALIDANDO"))
        );
        assert_eq!(app.mode, OperationMode::Auto);
    }

    /// §16 #9: el sizing usa min(saldo, max_order_amount) — con un tope de
    /// 1 USDT el ciclo no supera ni el minNotional de BTCUSDT (5 USDT): el
    /// tope SÍ limita la orden (nunca se opera por encima de lo permitido).
    #[tokio::test]
    async fn t09_auto_respeta_max_order_amount() {
        let mut app = app_auto_ejecutable();
        app.risk.config.max_order_amount = dec!(1);
        app.maybe_auto_trigger().await;
        let out = outcome(&app);
        assert!(out.contains("sizing rechazado"), "{out}");
        assert!(out.contains("MinNotional"), "{out}");
        assert_eq!(app.execution_counter, 0);
        // El capital de sizing resultante es exactamente min(13.93, 1.00):
        assert_eq!(
            app.initial_amount.min(app.risk.config.max_order_amount),
            dec!(1)
        );
    }

    /// §16 #12: AUTO entra por `execute_protected_burst` (el MISMO flujo de
    /// [T]): ante el mismo estado, manual y automático producen el MISMO
    /// resultado (el automático solo añade su etiqueta §13) — no existe ruta
    /// de ejecución paralela.
    #[tokio::test]
    async fn t12_auto_usa_execute_protected_burst_existente() {
        let mut auto_app = app_auto_ejecutable();
        auto_app.maybe_auto_trigger().await;
        let auto_out = outcome(&auto_app);
        assert!(
            auto_out.starts_with("AUTO → BLOCKED — RECHAZO SIN ÓRDENES:"),
            "{auto_out}"
        );

        let mut manual_app = app_auto_ejecutable();
        manual_app.mode = OperationMode::Manual;
        manual_app.execute_protected_burst(false, false).await;
        assert_eq!(
            auto_out.trim_start_matches("AUTO → BLOCKED — "),
            outcome(&manual_app),
            "mismo pipeline, mismos gates, mismo resultado"
        );
    }

    /// §16 #13: el disparo AUTO entra por la MISMA revalidación/pipeline que
    /// dimensiona LEG2 y LEG3 con los fills REALES de la pata anterior (su
    /// único punto de entrada es `execute_protected_burst`). Herméticamente
    /// no hay fills sin cliente REST: la matemática de fills compartida está
    /// cubierta por los tests existentes
    /// (`leg3_from_received_sells_all_real_received_without_dividing`,
    /// `classify_fill` y `computes_real_net_profit_from_fill_numbers`).
    #[tokio::test]
    async fn t13_auto_entra_por_el_pipeline_de_fills_reales() {
        let mut app = app_auto_ejecutable();
        app.maybe_auto_trigger().await;
        // Llegó al punto donde el pipeline pasaría a usar los fills reales:
        assert!(
            app.conn_logs
                .iter()
                .any(|l| l.contains("Beneficio EJECUTABLE"))
        );
        let out = outcome(&app);
        assert!(
            out.starts_with("AUTO → BLOCKED —"),
            "tag is_auto en el flujo: {out}"
        );
        assert!(out.contains("cliente REST no configurado"), "{out}");
    }

    /// §16 #15: TODO válido pero sin cliente REST → NINGUNA orden y la
    /// tentativa ni siquiera cuenta como ejecución (§1/§4).
    #[tokio::test]
    async fn t15_auto_no_ejecuta_sin_cliente_rest() {
        let mut app = app_auto_ejecutable();
        app.maybe_auto_trigger().await;
        let rep = app
            .execution_report
            .as_ref()
            .expect("el rechazo deja informe");
        assert!(
            rep.outcome.contains("cliente REST no configurado"),
            "{}",
            rep.outcome
        );
        assert!(
            rep.legs.iter().all(|l| l.state.is_empty()),
            "ninguna pata con estado de orden: {:?}",
            rep.legs
        );
        assert_eq!(app.execution_counter, 0);
        assert_eq!(app.auto_session_executions, 0);
        assert!(
            !app.auto_demote_pending,
            "nunca llegó al punto de no retorno"
        );
    }
}
