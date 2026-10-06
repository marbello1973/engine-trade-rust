mod burst;
mod market;

use crossterm::event::EventStream;
use domain::path::{LEG1, LEG2, LEG3, PATH_SYMBOL};
use engine::startup::EngineInstance;
use exchange::{BinanceRestClient, OrderBookTicker, SymbolFilter};
use futures_util::StreamExt;
use risk::{RiskManager, risk::RiskConfig};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use storage::{AuditEventType, AuditRecord, OrderAudit, Storage};
use strategy::strategy::ArbitragePath;
use tokio::sync::mpsc;

use crate::tui;
use crate::ui;
use telegram::TelegramNotifier;

/// §20: el TOP de la TUI muestra como máximo 5 oportunidades inicialmente.
const SCAN_TOP_N: usize = 5;
/// §18: re-evaluar los candidatos como máximo 1 vez por segundo (los tickers
/// llegan a decenas por segundo; evaluar por cada uno sería gasto inútil).
const SCAN_INTERVAL_MS: u64 = 1_000;

/// PASO 5 (§Recuperación): estados explícitos de una ejecución. `Idle` es el
/// reposo inicial (antes de la primera ráfaga); los otros nueve son los del
/// paso. Las transiciones se trazan en `conn_logs` (`set_execution_state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionState {
    /// Sin ejecución aún (arranque o reinicio de sesión).
    Idle,
    /// Pata 1 fallida SIN posición tomada (error o executedQty final = 0) — no
    /// bloquea: no hay activo que recuperar.
    Leg1Failed,
    /// Fill parcial en la pata 1: hay BTC real retenido.
    Leg1Partial,
    /// Pata 2 no ejecutable o fallida con BTC retenido de la pata 1 (el
    /// rollback lo recupera).
    Leg2Failed,
    /// Fill parcial en la pata 2: hay ETH real retenido.
    Leg2Partial,
    /// Pata 3 fallida con ETH retenido de la pata 2 (el rollback lo recupera).
    Leg3Failed,
    /// Fill parcial en la pata 3: queda ETH sin vender.
    Leg3Partial,
    /// Recuperación en curso (o fallida): posición real sin resolver.
    RollbackRequired,
    /// Posición recuperada con la lógica de rollback (vuelta a flat) — no bloquea.
    RecoveryCompleted,
    /// Las 3 patas completadas con fills reales — no bloquea.
    ExecutionCompleted,
}

impl ExecutionState {
    /// Nombre canónico del estado (logs, guard y TUI del PASO 9).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "IDLE",
            Self::Leg1Failed => "LEG1_FAILED",
            Self::Leg1Partial => "LEG1_PARTIAL",
            Self::Leg2Failed => "LEG2_FAILED",
            Self::Leg2Partial => "LEG2_PARTIAL",
            Self::Leg3Failed => "LEG3_FAILED",
            Self::Leg3Partial => "LEG3_PARTIAL",
            Self::RollbackRequired => "ROLLBACK_REQUIRED",
            Self::RecoveryCompleted => "RECOVERY_COMPLETED",
            Self::ExecutionCompleted => "EXECUTION_COMPLETED",
        }
    }

    /// `true` = hay una posición real sin resolver → NO se envía ninguna
    /// orden nueva (guard de `execute_protected_burst`). Los fallos sin
    /// posición y los cierres de ciclo quedan fuera.
    pub fn blocks_new_orders(&self) -> bool {
        matches!(
            self,
            Self::Leg1Partial | Self::Leg2Partial | Self::Leg3Partial | Self::RollbackRequired
        )
    }
}

/// PASO 8 (§Modo de operación): modo de ejecución del bot.
/// - `Observe`: solo análisis/escaneo — NINGÚN trigger de orden (ni `[T]` ni auto).
/// - `Manual`: la tecla `[T]` puede disparar ráfagas (único trigger LIVE en Stage 3).
/// - `Auto`: trigger automático. **Deshabilitado en Stage 3**: no existe ninguna
///   ruta de código que lo seleccione (ni tecla ni configuración); por eso el
///   `Default` del enum — y el modo "de reposo" del sistema — es `Observe`
///   y Stage 3 arranca en `Manual` (ver init en `App::new`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OperationMode {
    #[default]
    Observe,
    Manual,
    /// ETAPA 4 (§3): alcanzable SOLO con la tecla explícita `[A]`
    /// (`App::toggle_auto`) — nunca se entra a AUTO automáticamente.
    Auto,
}

/// ETAPA 4 (§4): número máximo de ráfagas que AUTO puede ejecutar por
/// activación. Al completarse la ejecución el modo vuelve solo a OBSERVE;
/// re-armar con `[P]`+`[A]` exige que el operador audite antes.
pub(crate) const MAX_AUTO_EXECUTIONS: u32 = 1;

impl OperationMode {
    /// Nombre canónico (logs y badge TUI del PASO 9).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Observe => "OBSERVE",
            Self::Manual => "MANUAL",
            Self::Auto => "AUTO",
        }
    }

    /// ¿Puede disparar una ráfaga manual `[T]`/`[F]`?
    pub fn can_manual(&self) -> bool {
        matches!(self, Self::Manual)
    }

    /// ¿Puede disparar el trigger automático? Solo `Auto` (ETAPA 4 §3);
    /// OBSERVE y MANUAL nunca disparan trigger automático.
    pub fn can_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    /// Tecla `[P]`: alterna `Manual ↔ Observe` — **nunca llega a `Auto`**
    /// (la única entrada a AUTO es la tecla explícita `[A]`).
    pub fn toggle_pause(&self) -> Self {
        match self {
            Self::Manual => Self::Observe,
            _ => Self::Manual,
        }
    }
}

/// PASO 9 (§TUI): fila de una pata del panel EXECUTION — derivada de
/// `OrderAudit` (los campos vacíos se muestran como "—" en la TUI).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegRow {
    pub state: String,
    pub symbol: String,
    pub requested: String,
    pub executed: String,
    pub avg_fill: String,
    pub fee: String,
}

/// PASO 9 (§TUI): informe de la última ejecución para el panel de la TUI.
/// Los números de cartera/P&L se rellenan en `log_real_pnl` (misma única
/// fuente que el bloque 📊 y la auditoría — sin matemática duplicada).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecutionReport {
    /// EXECUTION #N — solo las ráfagas que llegaron a enviar la pata 1.
    pub n: u64,
    pub legs: [LegRow; 3],
    pub initial_portfolio: String,
    pub final_portfolio: String,
    pub real_pnl: String,
    pub real_pnl_pct: String,
    /// Resultado final o MOTIVO EXACTO del último rechazo/fallo/rollback.
    pub outcome: String,
    /// Marcadores: ⚠️ PARCIAL / ↩️ ROLLBACK / ⛔ COMISIÓN / 🐌 SLIPPAGE / …
    pub flags: Vec<String>,
}

pub struct App {
    pub engine: EngineInstance,
    pub path: ArbitragePath,
    pub initial_amount: Decimal,
    pub session_start_capital: Decimal,
    /// Gestor de riesgo (cooldown, circuit breaker y drawdown)
    pub risk: RiskManager,
    pub cycle_count: u64,
    /// Tickers recibidos del WS en total (incluye cuando el motor está pausado):
    /// métrica de salud del consumidor, correlacionable con "WS stats" del log.
    pub ticker_count: u64,
    /// PASO 8 (§Modo de operación): modo activo del bot. Sustituye al antiguo
    /// `is_running: bool` — `[P]` alterna OBSERVE/MANUAL; la tecla explícita
    /// `[A]` (ETAPA 4 §3) entra/sale de MANUAL ↔ AUTO.
    pub mode: OperationMode,
    /// PASO 9 (§TUI): contador de ráfagas REALES que llegaron a enviar la
    /// pata 1 (número del panel `EXECUTION #N`).
    pub execution_counter: u64,
    /// PASO 9 (§TUI): informe de la última ejecución para el panel TUI.
    pub execution_report: Option<ExecutionReport>,
    pub should_quit: bool,
    pub accumulated_profit: Decimal,
    pub executed_orders_count: u64,
    pub rollback_count: u64,
    pub auto_trigger_count: u64,
    /// ETAPA 4 (§4): ejecuciones de AUTO en la activación actual — se reinicia
    /// a 0 al entrar con `[A]` y se limita a `MAX_AUTO_EXECUTIONS` (defensa en
    /// profundidad: la democión automática a OBSERVE ya lo impide igualmente).
    pub auto_session_executions: u32,
    /// ETAPA 4 (§5): `last_scan_ms` del último snapshot de escaneo con el que
    /// ya se evaluó el trigger automático — un solo intento por snapshot
    /// (dedup: no repetir el mismo candidato).
    auto_attempted_scan_ms: Option<u64>,
    /// ETAPA 4 (§4/§10): `true` desde que una ejecución AUTO pasa el punto de
    /// no retorno (`begin_execution_report`) hasta su cierre — el finalize lo
    /// consume para etiquetar `AUTO → COMPLETED/FAILED` y volver SOLO a
    /// OBSERVE (`MAX_AUTO_EXECUTIONS = 1`).
    auto_demote_pending: bool,
    pub ticker_prices: [String; 3],
    /// A-2: liquidez del lado de cada operación (askQty BTCUSDT/ETHBTC,
    /// bidQty ETHUSDT) tal y como llega del bookTicker.
    pub ticker_qtys: [String; 3],
    /// SEGUNDA ETAPA §6: tickers de TODOS los símbolos suscritos, con marca
    /// temporal de recepción para poder rechazar STALE_TICKER.
    pub ticker_store: domain::ticker::TickerStore,
    /// Frescura máxima de ticker en ms (TRADING_TICKER_MAX_AGE_MS, default 5000).
    /// Consumido por la evaluación de candidatos → STALE_TICKER (Paso 3).
    pub ticker_max_age_ms: u64,
    /// SEGUNDA ETAPA §2-§5: triángulos descubiertos desde exchangeInfo.
    /// Solo evaluación/ranking: este etapa NO ejecuta órdenes sobre ellos.
    pub candidates: Vec<domain::discovery::TriangleCandidate>,
    /// SEGUNDA ETAPA §15/§20: último ranking (TOP 5 + contadores + rechazos).
    /// Solo lectura para la TUI: esta etapa no ejecuta órdenes (§21).
    pub scan_report: domain::ranking::ScanReport,
    /// Timestamp (ms) del último `refresh_scan` (throttle §18: no re-evaluar
    /// todos los candidatos por cada ticker recibido).
    last_scan_ms: u64,
    /// Nº real de streams `@bookTicker` suscritos en el WS (derivados de
    /// exchangeInfo; 0 en modo Mock). Para el panel de diagnóstico.
    pub ws_subscribed_streams: usize,
    pub logs: Vec<String>,
    pub conn_logs: Vec<String>,
    pub ws_status: String,
    pub environment: String,
    pub rest_client: Option<BinanceRestClient>,
    pub taker_fee_rate: Decimal,
    /// Umbral mínimo de beneficio neto (ratio, de TRADING_MIN_PROFIT_THRESHOLD)
    /// para los disparos manuales; el de la estrategia vive en su config.
    pub min_profit_threshold: Decimal,
    /// PASO 0 (§Comisión): motivo del bloqueo de la ejecución LIVE cuando la
    /// comisión REAL de la cuenta difiere de TRADING_TAKER_FEE_RATE (o aún no
    /// se ha verificado). `Some(...)` = bloqueado; `None` = verificado OK o
    /// modo Mock (sin comisión real que comprobar).
    pub commission_block: Option<String>,
    /// PASO 7 (§Parada de emergencia): `true` = ninguna orden se envía — el
    /// guard es lo PRIMERO de `execute_protected_burst` (antes de cualquier
    /// llamada a red). Se arma/desarma con la tecla 'X' y al armar también se
    /// pausa el trigger automático.
    pub emergency_stop: bool,
    /// PASO 5 (§Recuperación): estado explícito de la última ejecución (la
    /// máquina de estados completa está en [`ExecutionState`]). El guard de
    /// `execute_protected_burst` bloquea mientras `blocks_new_orders()` sea
    /// `true` (posición real sin resolver: parcial o rollback fallido).
    pub execution_state: ExecutionState,
    /// Motivo legible del estado actual (logs, guard y TUI).
    pub state_reason: String,
    pub storage: Storage,
    pub btc_balance: Decimal,
    pub eth_balance: Decimal,
    pub other_balances_usd: Decimal,

    pub symbol_filters: std::collections::HashMap<String, SymbolFilter>,

    // 📊 VISOR DE REPORTE HISTÓRICO
    pub show_report_modal: bool,
    pub telegram: TelegramNotifier,
}

impl App {
    /// Empuja un mensaje a los dos canales de log de la TUI (actividad y conexión).
    fn push_log(&mut self, msg: String) {
        self.logs.push(msg.clone());
        self.conn_logs.push(msg);
    }

    /// Registra un evento en audit_log.jsonl con timestamp y número de ciclo actuales.
    #[allow(clippy::too_many_arguments)]
    fn log_audit_event(
        &mut self,
        event_type: AuditEventType,
        path_symbol: &str,
        initial_capital: Decimal,
        final_capital: Decimal,
        profit_loss: Decimal,
        orders: Vec<OrderAudit>,
        notes: String,
    ) {
        let _ = self.storage.log_audit(&AuditRecord {
            timestamp_ms: Storage::get_timestamp_ms(),
            cycle_number: self.cycle_count,
            event_type,
            path_symbol: path_symbol.to_string(),
            initial_capital,
            final_capital,
            profit_loss,
            orders,
            notes,
        });
    }

    /// Precios spot (BTC, ETH) usados para valorar el portfolio desde los tickers.
    fn portfolio_prices(&self) -> (Decimal, Decimal) {
        let btc_price = Decimal::from_str_exact(&self.ticker_prices[0]).unwrap_or_default();
        let eth_price = Decimal::from_str_exact(&self.ticker_prices[2]).unwrap_or_default();
        (btc_price, eth_price)
    }

    pub fn new(
        engine: EngineInstance,
        environment: String,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let config = config::Config::new();
        let initial_amount = config.trading.initial_capital;
        let taker_fee_rate = config.trading.taker_fee_rate;
        let min_profit_threshold = config.trading.min_profit_threshold;

        let path = domain::path::default_path()?;

        // Intentar descifrar claves API desde systemd-creds (~/.config/keys/binance_*.cred)
        let (api_key, secret_key, key_source) = match (
            config::credentials::load_systemd_credential(
                "~/.config/keys/binance_api_key_live.cred",
            ),
            config::credentials::load_systemd_credential(
                "~/.config/keys/binance_secret_key_live.cred",
            ),
        ) {
            (Some(k), Some(s)) => (k, s, "🔐 systemd-creds (LIVE Cifrado)"),
            _ => (
                config.binance.api_key.clone(),
                config.binance.secret_key.clone(),
                "📄 .env (Variables de entorno)",
            ),
        };

        let rest_client = if config::environment::uses_real_api(&environment) {
            Some(BinanceRestClient::new(
                api_key,
                secret_key,
                config.binance.rest_url.clone(),
            ))
        } else {
            None
        };

        let max_drawdown_pct = config.trading.max_drawdown_pct;
        let cooldown_duration_secs = config.trading.cooldown_secs;

        // Los valores efectivos de protección viven en RiskConfig (RiskManager),
        // ahora todos desde el .env: Max DD / cooldown de rollback / debounce de
        // ráfaga (TRADING_MAX_DRAWDOWN_PCT, TRADING_COOLDOWN_SECS,
        // TRADING_AUTO_BURST_COOLDOWN_SECS). Antes mandaban los defaults (0.03/30s/5s).
        // Este es el ÚNICO RiskManager del sistema: el motor lo recibe en cada tick.
        let risk = RiskManager::new(
            RiskConfig {
                max_drawdown_pct: config.trading.max_drawdown_pct,
                cooldown_duration_secs: config.trading.cooldown_secs,
                auto_burst_cooldown_secs: config.trading.auto_burst_cooldown_secs,
                // PASO 7: slippage y tope por ráfaga también desde el .env
                // (antes mandaban los defaults del RiskConfig hardcodeados).
                max_slippage_tolerance: config.trading.max_slippage_tolerance,
                max_order_amount: config.trading.max_order_amount,
            },
            initial_amount,
        );

        let mut storage = Storage::new();
        let _ = storage.log_audit(&AuditRecord {
            timestamp_ms: Storage::get_timestamp_ms(),
            cycle_number: 0,
            event_type: AuditEventType::EngineStateChange,
            path_symbol: PATH_SYMBOL.to_string(),
            initial_capital: initial_amount,
            final_capital: initial_amount,
            profit_loss: dec!(0.0),
            orders: vec![],
            notes: "Inicio de sesión con Trigger Automático de Mercado, Protección Activa y Visor de Reporte".to_string(),
        });

        // PASO 0 (§Comisión): con API real la ejecución arranca BLOQUEADA hasta
        // verificar takerCommission contra la cuenta (get_account_info en
        // fetch_real_balances). En Mock no hay comisión real → sin bloqueo.
        let commission_block = if rest_client.is_some() {
            Some("comisión real sin verificar (pendiente de get_account_info)".to_string())
        } else {
            None
        };

        Ok(Self {
            engine,
            path,
            initial_amount,
            session_start_capital: initial_amount,
            risk,
            cycle_count: 0,
            ticker_count: 0,
            // PASO 8 (§Modo de operación): default del sistema = OBSERVE (el
            // `Default` del enum), pero Stage 3 trabaja en MANUAL — "[T] es el
            // único disparador LIVE autorizado" y AUTO permanece deshabilitado
            // (ningún código puede seleccionarlo).
            mode: OperationMode::Manual,
            execution_counter: 0,
            execution_report: None,
            should_quit: false,
            accumulated_profit: dec!(0.0),
            executed_orders_count: 0,
            rollback_count: 0,
            auto_trigger_count: 0,
            auto_session_executions: 0,
            auto_attempted_scan_ms: None,
            auto_demote_pending: false,
            ticker_prices: ["0.00".to_string(), "0.00".to_string(), "0.00".to_string()],
            ticker_qtys: ["0.00".to_string(), "0.00".to_string(), "0.00".to_string()],
            ticker_store: domain::ticker::TickerStore::default(),
            ticker_max_age_ms: config.trading.ticker_max_age_ms,
            candidates: Vec::new(),
            scan_report: domain::ranking::ScanReport::default(),
            last_scan_ms: 0,
            ws_subscribed_streams: 0,
            logs: vec!["Motor conectado. Escuchando mercado [ETAPA 3: solo disparo manual 'T']... [Teclas: 'T' Disparo | 'F' Fallo | 'V' Reporte Modal | 'R' Reset | 'B' Saldo]".to_string()],
            conn_logs: vec![
                format!("Conexión WS establecida con {}", config.binance.ws_url),
                "Escuchando streams @bookTicker: triángulos descubiertos desde exchangeInfo + canónicos (BTCUSDT, ETHBTC, ETHUSDT)".to_string(),
                "⚡ ETAPA 4: ejecución LIVE — disparo manual con [T] (Stage 3) o trigger automático vía AUTO con [A] (máx. 1 ejecución por activación; vuelve a OBSERVE tras ejecutar)".to_string(),
                format!("🛡️ Protecciones Activas: Cooldown ({}s tras Rollback) | Circuit Breaker (-{:.1}% Max DD)", cooldown_duration_secs, max_drawdown_pct * dec!(100.0)),
                "📊 VISOR DE REPORTE HISTÓRICO: DISPONIBLE (Presiona 'V')".to_string(),
                if rest_client.is_some() {
                    format!("Cliente REST HMAC-SHA256: CONECTADO [Claves: {}]", key_source)
                } else {
                    "Cliente REST HMAC-SHA256: DESACTIVADO (Modo Mock)".to_string()
                },
            ],
            ws_status: "CONECTADO".to_string(),
            environment: environment.clone(),
            rest_client,
            taker_fee_rate,
            min_profit_threshold,
            commission_block,
            emergency_stop: false,
            execution_state: ExecutionState::Idle,
            state_reason: String::new(),
            storage,
            symbol_filters: {
                let mut map = std::collections::HashMap::new();
                map.insert(LEG1.to_string(), SymbolFilter::default_for(LEG1));
                map.insert(LEG2.to_string(), SymbolFilter::default_for(LEG2));
                map.insert(LEG3.to_string(), SymbolFilter::default_for(LEG3));
                map
            },
            show_report_modal: false,
            btc_balance: dec!(0.0),
            eth_balance: dec!(0.0),
            other_balances_usd: dec!(0.0),
            telegram: {
                let notifier = TelegramNotifier::from_env();
                notifier.notify_startup(&environment, &initial_amount.to_string());
                notifier
            },
        })
    }

    pub fn is_in_cooldown(&self) -> (bool, u64) {
        self.risk.is_in_cooldown()
    }

    pub fn check_circuit_breaker(&mut self) {
        if let Some(drawdown_pct) = self.risk.check_circuit_breaker(self.initial_amount) {
            // PASO 8: el breaker fuerza OBSERVE (ni `[T]` ni auto — además del
            // guard propio del breaker en la ráfaga). Se sale de MANUAL con 'R'+'P'.
            self.mode = OperationMode::Observe;

            let msg = format!(
                "🛑 CIRCUIT BREAKER ACTIVADO: Pérdida acumulada del {:.2}% supera el máximo permitido ({:.2}%). Motor PAUSADO.",
                drawdown_pct,
                self.risk.max_drawdown_pct * dec!(100.0)
            );
            self.push_log(msg);
            self.telegram.notify_circuit_breaker(
                &format!("{:.2}", drawdown_pct),
                &self.initial_amount.to_string(),
            );

            self.log_audit_event(
                AuditEventType::EngineStateChange,
                "USDT",
                self.risk.peak_capital,
                self.initial_amount,
                self.initial_amount - self.risk.peak_capital,
                vec![],
                format!(
                    "Circuit Breaker activado por Drawdown del {:.2}%",
                    drawdown_pct
                ),
            );
        }
    }

    /// ETAPA 4 (§3): única vía de entrada/salida de AUTO — la tecla explícita
    /// `[A]`, nunca automática. Guardias anti-activación accidental:
    /// - desde OBSERVE hay que pasar antes por MANUAL con `[P]`;
    /// - con breaker activo o con comisión discrepante, AUTO queda BLOQUEADO
    ///   (§2: se registra el motivo exacto);
    /// - al entrar se reinicia el contador de sesión (§4: `MAX_AUTO_EXECUTIONS`
    ///   por activación → la ejecución completada vuelve sola a OBSERVE).
    pub fn toggle_auto(&mut self) {
        match self.mode {
            OperationMode::Observe => {
                self.push_log(
                    "⚠️ 'A': sal primero de OBSERVE con '[P]' (→ MANUAL) antes de activar AUTO."
                        .to_string(),
                );
            }
            OperationMode::Auto => {
                // Salida manual de AUTO: siempre permitida (camino seguro).
                self.mode = OperationMode::Manual;
                self.push_log("🤖 MODO: AUTO → MANUAL (salida manual con '[A]').".to_string());
            }
            OperationMode::Manual => {
                if self.risk.circuit_breaker_triggered {
                    self.push_log(
                        "⛔ AUTO NO ACTIVADO: circuit breaker activo — resetéalo con '[R]' primero."
                            .to_string(),
                    );
                    return;
                }
                if let Some(reason) = self.commission_block.clone() {
                    // §2: discrepancia de comisión ⇒ AUTO = BLOQUEADO y se
                    // registra el motivo exacto.
                    self.push_log(format!("⛔ AUTO = BLOQUEADO (comisión): {}", reason));
                    return;
                }
                self.auto_session_executions = 0;
                self.mode = OperationMode::Auto;
                self.push_log(format!(
                    "🤖 MODO: MANUAL → AUTO (§4: máx. {} ejecución por activación; al ejecutar vuelve solo a OBSERVE; '[A]' sale a MANUAL)",
                    MAX_AUTO_EXECUTIONS
                ));
            }
        }
    }

    pub async fn run(
        &mut self,
        terminal: &mut tui::TuiTerminal,
        mut rx: mpsc::Receiver<OrderBookTicker>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut reader = EventStream::new();

        self.refresh_state().await;

        while !self.should_quit {
            terminal.draw(|frame| ui::render(frame, self))?;

            tokio::select! {
                Some(ticker) = rx.recv() => {
                    let _ = self.on_ticker_received(ticker).await;
                    // DRENAJE EN LOTE (§6 confiabilidad): procesar de una vez
                    // todos los tickers ya acumulados en el canal SIN redibujar
                    // la TUI entre mensajes. Antes era 1 draw por ticker
                    // (≈127 msg/s con 725 streams): el canal (100) saturaba por
                    // backpressure y Binance cerraba la conexión cada 1,5-2 min
                    // (ResetWithoutClosingHandshake) → picos de STALE_TICKER.
                    // El drenaje vacía el canal en µs, así que el bucle siempre
                    // converge (drenar ≫ producir) y no puede hambrear al teclado.
                    while let Ok(ticker_pendiente) = rx.try_recv() {
                        let _ = self.on_ticker_received(ticker_pendiente).await;
                    }
                }

                Some(Ok(crossterm::event::Event::Key(key_event))) = reader.next() => {
                    match key_event.code {
                        crossterm::event::KeyCode::Char('q') | crossterm::event::KeyCode::Char('Q') => {
                            if self.show_report_modal {
                                self.show_report_modal = false;
                            } else {
                                self.should_quit = true;
                            }
                        }
                        crossterm::event::KeyCode::Char('v') | crossterm::event::KeyCode::Char('V') => {
                            self.show_report_modal = !self.show_report_modal;
                            if self.show_report_modal {
                                self.logs.push("📊 Visor de Reporte Histórico ABIERTO".to_string());
                            } else {
                                self.logs.push("📊 Visor de Reporte Histórico CERRADO".to_string());
                            }
                        }
                        crossterm::event::KeyCode::Esc => {
                            if self.show_report_modal {
                                self.show_report_modal = false;
                                self.logs.push("📊 Visor de Reporte Histórico CERRADO".to_string());
                            }
                        }
                        crossterm::event::KeyCode::Char('p') | crossterm::event::KeyCode::Char('P') => {
                            if self.risk.circuit_breaker_triggered {
                                self.logs.push("⚠️ No se puede pasar a MANUAL: Circuit Breaker activo. Presiona 'R' para resetear.".to_string());
                            } else {
                                // PASO 8: [P] alterna OBSERVE ↔ MANUAL. AUTO no
                                // es seleccionable (Stage 3: deshabilitado).
                                let anterior = self.mode;
                                self.mode = self.mode.toggle_pause();
                                self.logs.push(format!(
                                    "⏸️ MODO: {} → {} (AUTO no se toca con [P]: solo con [A])",
                                    anterior.as_str(),
                                    self.mode.as_str()
                                ));
                            }
                        }
                        crossterm::event::KeyCode::Char('r') | crossterm::event::KeyCode::Char('R') => {
                            self.risk.reset_circuit_breaker(self.initial_amount);
                            // PASO 7/8: el reset del breaker NO rearma nada por
                            // sí solo — con el breaker activo el modo quedó en
                            // OBSERVE; 'P' es quien vuelve a MANUAL.
                            let msg = "🔄 RESET MANUAL DE RISK MANAGER: Circuit Breaker desactivado (pulsa 'P' para volver a MANUAL si estabas pausado).".to_string();
                            self.push_log(msg);
                        }
                        crossterm::event::KeyCode::Char('t') | crossterm::event::KeyCode::Char('T') => {
                            self.logs.push("🎯 Presionado 'T': evaluando rentabilidad antes de la ráfaga manual...".to_string());
                            self.try_manual_burst('T').await;
                        }
                        crossterm::event::KeyCode::Char('f') | crossterm::event::KeyCode::Char('F') => {
                            self.logs.push("🧪 Presionado 'F': evaluando rentabilidad antes de SIMULAR FALLO EN PATA 3...".to_string());
                            self.try_manual_burst('F').await;
                        }
                        crossterm::event::KeyCode::Char('b') | crossterm::event::KeyCode::Char('B') => {
                            let msg = "🔍 Presionado 'B': Sincronizando saldos y filtros con Binance...".to_string();
                            self.push_log(msg);
                            self.refresh_state().await;
                        }
                        crossterm::event::KeyCode::Char('a') | crossterm::event::KeyCode::Char('A') => {
                            // ETAPA 4 (§3): única vía explícita a AUTO — nunca
                            // automática; todas las guardias en `toggle_auto`.
                            self.toggle_auto();
                        }
                        crossterm::event::KeyCode::Char('x') | crossterm::event::KeyCode::Char('X') => {
                            // PASO 7 (§Parada de emergencia): mecanismo para
                            // detener nuevas ejecuciones. Al armar se pausa
                            // también el trigger automático.
                            if self.emergency_stop {
                                self.emergency_stop = false;
                                self.push_log(
                                    "🚨 Parada de emergencia DESARMADA: el modo actual sigue en OBSERVE — pulsa '[P]' para volver a MANUAL."
                                        .to_string(),
                                );
                            } else {
                                self.emergency_stop = true;
                                // PASO 8: armar la parada fuerza OBSERVE además
                                // de bloquear en el guard (doble candado).
                                self.mode = OperationMode::Observe;
                                self.push_log(
                                    "🚨🛑 PARADA DE EMERGENCIA ARMADA: ninguna orden se enviará hasta desarmar con 'X' (modo forzado a OBSERVE)."
                                        .to_string(),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod state_tests {
    use super::ExecutionState;

    /// PASO 5: los 9 estados del paso (más Idle) existen con su nombre
    /// canónico del documento (LEG1_FAILED, LEG*_PARTIAL, …).
    #[test]
    fn states_have_canonical_names() {
        assert_eq!(ExecutionState::Idle.as_str(), "IDLE");
        assert_eq!(ExecutionState::Leg1Failed.as_str(), "LEG1_FAILED");
        assert_eq!(ExecutionState::Leg1Partial.as_str(), "LEG1_PARTIAL");
        assert_eq!(ExecutionState::Leg2Failed.as_str(), "LEG2_FAILED");
        assert_eq!(ExecutionState::Leg2Partial.as_str(), "LEG2_PARTIAL");
        assert_eq!(ExecutionState::Leg3Failed.as_str(), "LEG3_FAILED");
        assert_eq!(ExecutionState::Leg3Partial.as_str(), "LEG3_PARTIAL");
        assert_eq!(
            ExecutionState::RollbackRequired.as_str(),
            "ROLLBACK_REQUIRED"
        );
        assert_eq!(
            ExecutionState::RecoveryCompleted.as_str(),
            "RECOVERY_COMPLETED"
        );
        assert_eq!(
            ExecutionState::ExecutionCompleted.as_str(),
            "EXECUTION_COMPLETED"
        );
    }

    /// PASO 5: solo los estados con posición real sin resolver bloquean
    /// órdenes nuevas (parciales + rollback fallido); los fallos sin posición
    /// y los cierres de ciclo NO bloquean.
    #[test]
    fn only_unresolved_positions_block_new_orders() {
        // Bloqueantes:
        assert!(ExecutionState::Leg1Partial.blocks_new_orders());
        assert!(ExecutionState::Leg2Partial.blocks_new_orders());
        assert!(ExecutionState::Leg3Partial.blocks_new_orders());
        assert!(ExecutionState::RollbackRequired.blocks_new_orders());
        // No bloqueantes:
        assert!(!ExecutionState::Idle.blocks_new_orders());
        assert!(!ExecutionState::Leg1Failed.blocks_new_orders());
        assert!(!ExecutionState::Leg2Failed.blocks_new_orders());
        assert!(!ExecutionState::Leg3Failed.blocks_new_orders());
        assert!(!ExecutionState::RecoveryCompleted.blocks_new_orders());
        assert!(!ExecutionState::ExecutionCompleted.blocks_new_orders());
    }

    /// PASO 5: estados transitorios de fallo → recuperación → cierre: la
    /// secuencia documentada LEGn_FAILED/LEGn_PARTIAL → ROLLBACK_REQUIRED →
    /// RECOVERY_COMPLETED es utilizable como cadena de transiciones.
    #[test]
    fn recovery_sequence_is_representable() {
        let sequence = [
            ExecutionState::Leg1Partial,
            ExecutionState::RollbackRequired,
            ExecutionState::RecoveryCompleted,
        ];
        // Con el paso activo (ROLLBACK_REQUIRED) se bloquea; al cerrar, no.
        assert!(sequence[0].blocks_new_orders());
        assert!(sequence[1].blocks_new_orders());
        assert!(!sequence[2].blocks_new_orders());
    }
}

#[cfg(test)]
mod mode_tests {
    use super::OperationMode;

    /// PASO 8: default del sistema = OBSERVE (nombres canónicos del doc).
    #[test]
    fn default_mode_is_observe() {
        assert_eq!(OperationMode::default(), OperationMode::Observe);
        assert_eq!(OperationMode::default().as_str(), "OBSERVE");
        assert_eq!(OperationMode::Manual.as_str(), "MANUAL");
        assert_eq!(OperationMode::Auto.as_str(), "AUTO");
    }

    /// PASO 8: gates de trigger — `[T]` solo en MANUAL; automático solo en
    /// AUTO (inalcanzable en Stage 3); OBSERVE no dispara nada.
    #[test]
    fn trigger_gates_per_mode() {
        assert!(!OperationMode::Observe.can_manual());
        assert!(!OperationMode::Observe.can_auto());
        assert!(OperationMode::Manual.can_manual());
        assert!(!OperationMode::Manual.can_auto());
        assert!(!OperationMode::Auto.can_manual());
        assert!(OperationMode::Auto.can_auto());
    }

    /// PASO 8: `[P]` solo alterna OBSERVE ↔ MANUAL y nunca produce AUTO,
    /// ni siquiera partiendo de un AUTO (hipotético) — solo degrada.
    #[test]
    fn toggle_pause_never_reaches_auto() {
        let mut m = OperationMode::Manual;
        for _ in 0..10 {
            m = m.toggle_pause();
            assert_ne!(m, OperationMode::Auto);
        }
        assert_eq!(m, OperationMode::Manual); // 10 toggles vuelven al inicio
        // Un AUTO imposible en Stage 3 nunca se perpetúa vía [P]:
        assert_eq!(OperationMode::Auto.toggle_pause(), OperationMode::Manual);
    }
}

/// ETAPA 4 (§3/§4): guardias de la tecla `[A]` — única vía de entrada a AUTO
/// y con contador de sesión para `MAX_AUTO_EXECUTIONS`. Herméticos: App
/// construida a mano (sin red ni credenciales), mismo harness que los
/// preflight tests del PASO 10.
#[cfg(test)]
mod auto_toggle_tests {
    use super::{MAX_AUTO_EXECUTIONS, OperationMode};
    use crate::app::burst::preflight_tests::app_under_test;

    /// §3: `[A]` solo entra a AUTO desde MANUAL; desde OBSERVE exige pasar
    /// antes por `[P]` (entrada nunca accidental).
    #[test]
    fn a_entra_a_auto_solo_desde_manual() {
        let mut app = app_under_test();
        assert_eq!(app.mode, OperationMode::Manual); // arranque en MANUAL
        app.toggle_auto();
        assert_eq!(app.mode, OperationMode::Auto);

        // Desde OBSERVE no se entra directo (se queda en OBSERVE y lo avisa).
        app.mode = OperationMode::Observe;
        app.toggle_auto();
        assert_eq!(app.mode, OperationMode::Observe);
        assert!(app.logs.iter().any(|l| l.contains("OBSERVE")));
    }

    /// §3: salir de AUTO con `[A]` va a MANUAL (camino seguro, nunca se queda
    /// clavado en AUTO).
    #[test]
    fn a_sale_de_auto_a_manual() {
        let mut app = app_under_test();
        app.mode = OperationMode::Auto;
        app.toggle_auto();
        assert_eq!(app.mode, OperationMode::Manual);
        assert!(app.logs.iter().any(|l| l.contains("AUTO → MANUAL")));
    }

    /// §2: con comisión discrepante no se puede entrar a AUTO y se registra
    /// el motivo exacto en el log.
    #[test]
    fn a_bloqueado_por_comision_discrepante() {
        let mut app = app_under_test();
        app.commission_block =
            Some("takerCommission real = 0.0750% ≠ TRADING_TAKER_FEE_RATE = 0.1000%".to_string());
        app.toggle_auto();
        assert_eq!(app.mode, OperationMode::Manual);
        assert!(
            app.logs
                .iter()
                .any(|l| l.contains("AUTO = BLOQUEADO") && l.contains("0.0750%"))
        );
    }

    /// §11: con el circuit breaker activo no se entra a AUTO.
    #[test]
    fn a_bloqueado_por_circuit_breaker() {
        let mut app = app_under_test();
        app.risk.circuit_breaker_triggered = true;
        app.toggle_auto();
        assert_eq!(app.mode, OperationMode::Manual);
        assert!(app.logs.iter().any(|l| l.contains("breaker activo")));
    }

    /// §4: entrar a AUTO reinicia el contador de la sesión (cada activación
    /// vuelve a tener `MAX_AUTO_EXECUTIONS` disponibles).
    #[test]
    fn a_entra_reinicia_contador_de_sesion() {
        let mut app = app_under_test();
        app.auto_session_executions = MAX_AUTO_EXECUTIONS; // agotadas
        app.toggle_auto();
        assert_eq!(app.mode, OperationMode::Auto);
        assert_eq!(app.auto_session_executions, 0);
        // y el límite sigue siendo 1 por activación
        assert_eq!(MAX_AUTO_EXECUTIONS, 1);
    }
}
