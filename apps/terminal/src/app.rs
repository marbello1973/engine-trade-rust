use reqwest::Client as HttpClient;

/// Notificador asíncrono no bloqueante para enviar alertas en tiempo real a Telegram (@Binance_engine_bot)
#[derive(Debug, Clone)]
pub struct TelegramNotifier {
    pub bot_token: String,
    pub chat_id: String,
    pub enabled: bool,
    http_client: HttpClient,
}

#[derive(serde::Serialize)]
struct TelegramSendMessagePayload<'a> {
    chat_id: &'a str,
    text: &'a str,
    parse_mode: &'a str,
    disable_web_page_preview: bool,
}

impl TelegramNotifier {
    pub fn new(bot_token: String, chat_id: String, enabled: bool) -> Self {
        Self {
            bot_token,
            chat_id,
            enabled,
            http_client: HttpClient::new(),
        }
    }

    pub fn from_env() -> Self {
        let bot_token = std::env::var("TELEGRAM_BOT_TOKEN")
            .unwrap_or_else(|_| "8900078466:AAF0TpK5RDGx0YcRbtrvQrqZlVTAXBNRRlE".to_string());
        let chat_id =
            std::env::var("TELEGRAM_CHAT_ID").unwrap_or_else(|_| "6781368741".to_string());
        let enabled = std::env::var("TELEGRAM_ENABLED")
            .map(|v| v.to_lowercase() == "true" || v == "1")
            .unwrap_or(true);

        Self::new(bot_token, chat_id, enabled)
    }

    pub async fn send_message(
        &self,
        text: &str,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if !self.enabled || self.bot_token.is_empty() || self.chat_id.is_empty() {
            return Ok(());
        }

        let url = format!("https://api.telegram.org/bot{}/sendMessage", self.bot_token);
        let payload = TelegramSendMessagePayload {
            chat_id: &self.chat_id,
            text,
            parse_mode: "HTML",
            disable_web_page_preview: true,
        };

        let response = self.http_client.post(&url).json(&payload).send().await?;

        if !response.status().is_success() {
            let err_body = response.text().await?;
            return Err(format!("Telegram API Error: {}", err_body).into());
        }

        Ok(())
    }

    pub fn send_async(&self, message: String) {
        if !self.enabled || self.bot_token.is_empty() || self.chat_id.is_empty() {
            return;
        }

        let notifier = self.clone();
        tokio::spawn(async move {
            if let Err(e) = notifier.send_message(&message).await {
                tracing::error!("❌ Error enviando notificación Telegram: {:?}", e);
            }
        });
    }

    pub fn notify_burst_completed(
        &self,
        env: &str,
        path: &str,
        pnl_usdt: &str,
        current_cap: &str,
        trigger: &str,
    ) {
        let text = format!(
            "🚀 <b>¡RÁFAGA DE ARBITRAJE EJECUTADA!</b>\n\n            <b>Entorno:</b> <code>{}</code>\n            <b>Ruta:</b> <code>{}</code>\n            <b>Disparo:</b> <code>{}</code>\n            <b>PnL Operación:</b> <code>{} USDT</code>\n            <b>Capital Actual:</b> <code>{} USDT</code>\n\n            🤖 <i>@Binance_engine_bot • Engine Trade Rust</i>",
            env.to_uppercase(),
            path,
            trigger,
            pnl_usdt,
            current_cap
        );
        self.send_async(text);
    }

    pub fn notify_circuit_breaker(&self, drawdown_pct: &str, current_cap: &str) {
        let text = format!(
            "🛑 <b>¡CIRCUIT BREAKER ACTIVADO!</b>\n\n            <b>Pérdida Acumulada:</b> <code>{}%</code>\n            <b>Capital Actual:</b> <code>{} USDT</code>\n            <b>Estado:</b> Motor PAUSADO automáticamente por gestión de riesgo.\n\n            ⚠️ <i>Usa 'R' en la terminal para reactivar el motor.</i>",
            drawdown_pct, current_cap
        );
        self.send_async(text);
    }

    pub fn notify_rollback(&self, leg: u8, reason: &str, current_cap: &str) {
        let text = format!(
            "🚨 <b>¡EMERGENCY ROLLBACK EJECUTADO!</b>\n\n            <b>Pata Fallida:</b> <code>Pata {}</code>\n            <b>Motivo:</b> <code>{}</code>\n            <b>Capital Actual:</b> <code>{} USDT</code>\n\n            🛡️ <i>Posición reestructurada automáticamente a USDT.</i>",
            leg, reason, current_cap
        );
        self.send_async(text);
    }

    pub fn notify_startup(&self, env: &str, capital: &str) {
        let text = format!(
            "🟢 <b>MOTOR TRADE RUST INICIADO</b>\n\n            <b>Entorno:</b> <code>{}</code>\n            <b>Capital Inicial:</b> <code>{} USDT</code>\n            <b>Estado:</b> Escuchando WebSocket en tiempo real.\n\n            📲 <i>Notificaciones activas en @Binance_engine_bot</i>",
            env.to_uppercase(),
            capital
        );
        self.send_async(text);
    }
}

use common::error::EngineError;
use crossterm::event::EventStream;
use engine::startup::EngineInstance;
use exchange::{BinanceRestClient, OrderBookTicker, OrderSide, OrderType, SymbolFilter};
use futures_util::StreamExt;
use models::symbol::Symbol;
use rust_decimal::Decimal;
use rust_decimal::prelude::*;
use rust_decimal_macros::dec;
use storage::{AuditEventType, AuditRecord, OrderAudit, Storage};
use strategy::strategy::ArbitragePath;
use tokio::sync::mpsc;

use crate::tui;
use crate::ui;

#[derive(Debug, Clone)]
pub struct DynamicOrderSizes {
    pub qty1_btc: String,
    pub qty2_eth: String,
    pub qty3_eth: String,
}

#[derive(Debug, Clone, Default)]
pub struct AuditSummary {
    pub total_records: usize,
    pub burst_completed_count: usize,
    pub rollback_count: usize,
    pub total_pnl: Decimal,
    pub recent_records: Vec<AuditRecord>,
}

pub struct App {
    pub engine: EngineInstance,
    pub path: ArbitragePath,
    pub initial_amount: Decimal,
    pub session_start_capital: Decimal,
    pub peak_capital: Decimal,
    pub cycle_count: u64,
    pub is_running: bool,
    pub should_quit: bool,
    pub accumulated_profit: Decimal,
    pub executed_orders_count: u64,
    pub rollback_count: u64,
    pub auto_trigger_count: u64,
    pub ticker_prices: [String; 3],
    pub logs: Vec<String>,
    pub conn_logs: Vec<String>,
    pub ws_status: String,
    pub environment: String,
    pub rest_client: Option<BinanceRestClient>,
    pub taker_fee_rate: Decimal,
    pub storage: Storage,
    pub btc_balance: Decimal,
    pub eth_balance: Decimal,

    // 🛡️ REGLAS DE PROTECCIÓN DE MERCADO Y COOLDOWN
    pub last_rollback_timestamp_ms: u64,
    pub last_auto_burst_timestamp_ms: u64,
    pub cooldown_duration_secs: u64,
    pub auto_burst_cooldown_secs: u64,
    pub max_drawdown_pct: Decimal,
    pub circuit_breaker_triggered: bool,
    pub symbol_filters: std::collections::HashMap<String, SymbolFilter>,

    // 📊 VISOR DE REPORTE HISTÓRICO
    pub show_report_modal: bool,
    pub telegram: TelegramNotifier,
}

/// Cargar credenciales cifradas con systemd-creds (~/.config/keys/binance_*.cred)
fn load_systemd_credential(path: &str) -> Option<String> {
    let expanded = if path.starts_with("~/") {
        if let Ok(home) = std::env::var("HOME") {
            path.replacen("~", &home, 1)
        } else {
            path.to_string()
        }
    } else {
        path.to_string()
    };

    if !std::path::Path::new(&expanded).exists() {
        return None;
    }

    let output = std::process::Command::new("systemd-creds")
        .args(["decrypt", &expanded])
        .output()
        .ok()?;

    if output.status.success() {
        let cred = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !cred.is_empty() {
            return Some(cred);
        }
    }
    None
}

impl App {
    pub fn new(
        engine: EngineInstance,
        environment: String,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let config = config::Config::new();
        let initial_amount = config.trading.initial_capital;
        let taker_fee_rate = config.trading.taker_fee_rate;

        let leg1 = Symbol::new("BTCUSDT")?;
        let leg2 = Symbol::new("ETHBTC")?;
        let leg3 = Symbol::new("ETHUSDT")?;
        let path = ArbitragePath { leg1, leg2, leg3 };

        // Intentar descifrar claves API desde systemd-creds (~/.config/keys/binance_*.cred)
        let (api_key, secret_key, key_source) = match (
            load_systemd_credential("~/.config/keys/binance_api_key_live.cred"),
            load_systemd_credential("~/.config/keys/binance_secret_key_live.cred"),
        ) {
            (Some(k), Some(s)) => (k, s, "🔐 systemd-creds (LIVE Cifrado)"),
            _ => (
                config.binance.api_key.clone(),
                config.binance.secret_key.clone(),
                "📄 .env (Variables de entorno)",
            ),
        };

        let rest_client = if environment.to_lowercase().contains("testnet")
            || environment.to_lowercase().contains("live")
        {
            Some(BinanceRestClient::new(
                api_key,
                secret_key,
                config.binance.rest_url.clone(),
            ))
        } else {
            None
        };

        let max_drawdown_pct = std::env::var("TRADING_MAX_DRAWDOWN_PCT")
            .ok()
            .and_then(|v| Decimal::from_str_exact(&v).ok())
            .unwrap_or(dec!(0.03));

        let cooldown_duration_secs = std::env::var("TRADING_COOLDOWN_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(30);

        let auto_burst_cooldown_secs = std::env::var("TRADING_AUTO_BURST_COOLDOWN_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(5);

        let mut storage = Storage::new();
        let _ = storage.log_audit(&AuditRecord {
            timestamp_ms: Storage::get_timestamp_ms(),
            cycle_number: 0,
            event_type: AuditEventType::EngineStateChange,
            path_symbol: "BTCUSDT-ETHBTC-ETHUSDT".to_string(),
            initial_capital: initial_amount,
            final_capital: initial_amount,
            profit_loss: dec!(0.0),
            orders: vec![],
            notes: "Inicio de sesión con Trigger Automático de Mercado, Protección Activa y Visor de Reporte".to_string(),
        });

        Ok(Self {
            engine,
            path,
            initial_amount,
            session_start_capital: initial_amount,
            peak_capital: initial_amount,
            cycle_count: 0,
            is_running: true,
            should_quit: false,
            accumulated_profit: dec!(0.0),
            executed_orders_count: 0,
            rollback_count: 0,
            auto_trigger_count: 0,
            ticker_prices: ["0.00".to_string(), "0.00".to_string(), "0.00".to_string()],
            logs: vec!["Motor conectado. Escuchando mercado [TRIGGER AUTOMÁTICO]... [Teclas: 'T' Disparo | 'F' Fallo | 'V' Reporte Modal | 'R' Reset | 'B' Saldo]".to_string()],
            conn_logs: vec![
                format!("Conexión WS establecida con {}", config.binance.ws_url),
                "Escuchando streams: btcusdt, ethbtc, ethusdt @bookTicker".to_string(),
                "⚡ TRIGGER AUTOMÁTICO EN TIEMPO REAL: ACTIVADO (Evaluación por Ticker)".to_string(),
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
            storage,
            last_rollback_timestamp_ms: 0,
            last_auto_burst_timestamp_ms: 0,
            cooldown_duration_secs: 30, // 30s de cooldown tras rollback
            auto_burst_cooldown_secs: 5,  // 5s de intervalo mínimo entre ráfagas automáticas
            max_drawdown_pct: dec!(0.03), // 3.0% Max Drawdown
            circuit_breaker_triggered: false,
            symbol_filters: {
                let mut map = std::collections::HashMap::new();
                map.insert("BTCUSDT".to_string(), SymbolFilter::default_for("BTCUSDT"));
                map.insert("ETHBTC".to_string(), SymbolFilter::default_for("ETHBTC"));
                map.insert("ETHUSDT".to_string(), SymbolFilter::default_for("ETHUSDT"));
                map
            },
            show_report_modal: false,
            btc_balance: dec!(0.0),
            eth_balance: dec!(0.0),
            telegram: {
                let notifier = TelegramNotifier::from_env();
                notifier.notify_startup(&environment, &initial_amount.to_string());
                notifier
            },
        })
    }

    /// Carga y calcula las métricas consolidadas leyendo audit_log.jsonl
    pub fn load_audit_summary(&self) -> AuditSummary {
        let path = &self.storage.audit_file_path;
        if !path.exists() {
            return AuditSummary::default();
        }

        let mut summary = AuditSummary::default();
        if let Ok(content) = std::fs::read_to_string(path) {
            let mut all_records = Vec::new();
            for line in content.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(record) = serde_json::from_str::<AuditRecord>(line) {
                    summary.total_records += 1;
                    match record.event_type {
                        AuditEventType::BurstCompleted => {
                            summary.burst_completed_count += 1;
                            summary.total_pnl += record.profit_loss;
                        }
                        AuditEventType::EmergencyRollback => {
                            summary.rollback_count += 1;
                            summary.total_pnl += record.profit_loss;
                        }
                        _ => {}
                    }
                    all_records.push(record);
                }
            }
            summary.recent_records = all_records.into_iter().rev().take(6).collect();
        }
        summary
    }

    pub fn is_in_cooldown(&self) -> (bool, u64) {
        let now = Storage::get_timestamp_ms();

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

    pub fn check_circuit_breaker(&mut self) {
        if self.initial_amount > self.peak_capital {
            self.peak_capital = self.initial_amount;
        }

        if self.peak_capital > dec!(0.0) {
            let drawdown = (self.peak_capital - self.initial_amount) / self.peak_capital;
            if drawdown >= self.max_drawdown_pct && !self.circuit_breaker_triggered {
                self.circuit_breaker_triggered = true;
                self.is_running = false;

                let msg = format!(
                    "🛑 CIRCUIT BREAKER ACTIVADO: Pérdida acumulada del {:.2}% supera el máximo permitido ({:.2}%). Motor PAUSADO.",
                    drawdown * dec!(100.0),
                    self.max_drawdown_pct * dec!(100.0)
                );
                self.logs.push(msg.clone());
                self.conn_logs.push(msg.clone());
                self.telegram.notify_circuit_breaker(
                    &format!("{:.2}", drawdown * dec!(100.0)),
                    &self.initial_amount.to_string(),
                );

                let _ = self.storage.log_audit(&AuditRecord {
                    timestamp_ms: Storage::get_timestamp_ms(),
                    cycle_number: self.cycle_count,
                    event_type: AuditEventType::EngineStateChange,
                    path_symbol: "USDT".to_string(),
                    initial_capital: self.peak_capital,
                    final_capital: self.initial_amount,
                    profit_loss: self.initial_amount - self.peak_capital,
                    orders: vec![],
                    notes: format!(
                        "Circuit Breaker activado por Drawdown del {:.2}%",
                        drawdown * dec!(100.0)
                    ),
                });
            }
        }
    }

    /// Descarga y actualiza los filtros operacionales reales desde Binance API (stepSize, minQty, minNotional)
    pub async fn sync_exchange_filters(&mut self) {
        if let Some(ref client) = self.rest_client {
            self.conn_logs.push(
                "🔍 Obteniendo filtros y reglas de precisión desde Binance REST API...".to_string(),
            );
            match client.fetch_exchange_info().await {
                Ok(filters) => {
                    for sf in filters {
                        let log_msg = format!(
                            "⚙️ Filtro Binance {}: stepSize={}, minQty={}, minNotional={}",
                            sf.symbol, sf.step_size, sf.min_qty, sf.min_notional
                        );
                        self.conn_logs.push(log_msg);
                        self.symbol_filters.insert(sf.symbol.clone(), sf);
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

    pub fn calculate_order_sizes(&self) -> Option<DynamicOrderSizes> {
        let btcusdt_ask = Decimal::from_str_exact(&self.ticker_prices[0]).ok()?;
        let ethbtc_ask = Decimal::from_str_exact(&self.ticker_prices[1]).ok()?;
        let ethusdt_ask = Decimal::from_str_exact(&self.ticker_prices[2]).ok()?;

        if btcusdt_ask <= dec!(0.0) || ethbtc_ask <= dec!(0.0) || ethusdt_ask <= dec!(0.0) {
            return None;
        }

        let f1 = self
            .symbol_filters
            .get("BTCUSDT")
            .cloned()
            .unwrap_or_else(|| SymbolFilter::default_for("BTCUSDT"));
        let f2 = self
            .symbol_filters
            .get("ETHBTC")
            .cloned()
            .unwrap_or_else(|| SymbolFilter::default_for("ETHBTC"));
        let f3 = self
            .symbol_filters
            .get("ETHUSDT")
            .cloned()
            .unwrap_or_else(|| SymbolFilter::default_for("ETHUSDT"));

        // 1. Pata 1: BTCUSDT (Buy BTC with USDT)
        let btc_raw = self.initial_amount / btcusdt_ask;
        let qty1_btc = f1.normalize_quantity(btc_raw);
        if f1.validate(qty1_btc, btcusdt_ask).is_err() {
            return None;
        }

        // 2. Pata 2: ETHBTC (Buy ETH with BTC)
        let net_btc = qty1_btc * (dec!(1.0) - self.taker_fee_rate);
        let eth_raw = net_btc / ethbtc_ask;
        let qty2_eth = f2.normalize_quantity(eth_raw);
        if f2.validate(qty2_eth, ethbtc_ask).is_err() {
            return None;
        }

        // 3. Pata 3: ETHUSDT (Sell ETH for USDT)
        let net_eth = qty2_eth * (dec!(1.0) - self.taker_fee_rate);
        let qty3_eth = f3.normalize_quantity(net_eth);
        if f3.validate(qty3_eth, ethusdt_ask).is_err() {
            return None;
        }

        Some(DynamicOrderSizes {
            qty1_btc: qty1_btc.to_string(),
            qty2_eth: qty2_eth.to_string(),
            qty3_eth: qty3_eth.to_string(),
        })
    }

    pub async fn fetch_real_balances(&mut self) {
        if let Some(ref client) = self.rest_client {
            self.conn_logs
                .push("🔍 Consultando saldos reales en Binance...".to_string());
            match client.get_account_info().await {
                Ok(account) => {
                    let mut usdt_free = dec!(0.0);
                    let mut btc_free = dec!(0.0);
                    let mut eth_free = dec!(0.0);

                    for b in &account.balances {
                        match b.asset.as_str() {
                            "USDT" => usdt_free = b.free.parse().unwrap_or_default(),
                            "BTC" => btc_free = b.free.parse().unwrap_or_default(),
                            "ETH" => eth_free = b.free.parse().unwrap_or_default(),
                            _ => {}
                        }
                    }

                    self.btc_balance = btc_free;
                    self.eth_balance = eth_free;

                    if usdt_free > dec!(0.0) {
                        if self.session_start_capital == dec!(0.0) {
                            self.session_start_capital = usdt_free;
                        }
                        self.initial_amount = usdt_free;
                        self.accumulated_profit = usdt_free - self.session_start_capital;
                    } else {
                        let warn_msg = "⚠️ Saldo Spot en Binance Mainnet es 0.00 USDT. Transfiere saldo a tu billetera Spot para operar en LIVE.".to_string();
                        self.conn_logs.push(warn_msg.clone());
                        self.logs.push(warn_msg);
                    }

                    self.check_circuit_breaker();

                    let msg = format!(
                        "💰 Saldos Reales -> USDT: {:.2} (Inicio: {:.2}) | BTC: {:.6} | ETH: {:.4}",
                        usdt_free, self.session_start_capital, btc_free, eth_free
                    );
                    self.conn_logs.push(msg.clone());
                    self.logs.push(msg);

                    let _ = self.storage.log_audit(&AuditRecord {
                        timestamp_ms: Storage::get_timestamp_ms(),
                        cycle_number: self.cycle_count,
                        event_type: AuditEventType::BalanceSync,
                        path_symbol: "USDT-BTC-ETH".to_string(),
                        initial_capital: usdt_free,
                        final_capital: usdt_free,
                        profit_loss: dec!(0.0),
                        orders: vec![],
                        notes: format!(
                            "Saldos actualizados: USDT={}, BTC={}, ETH={}",
                            usdt_free, btc_free, eth_free
                        ),
                    });
                }
                Err(e) => {
                    self.conn_logs
                        .push(format!("⚠️ Error al consultar saldos reales: {:?}", e));
                }
            }
        }
    }

    pub async fn run(
        &mut self,
        terminal: &mut tui::TuiTerminal,
        mut rx: mpsc::Receiver<OrderBookTicker>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut reader = EventStream::new();

        self.sync_exchange_filters().await;
        self.fetch_real_balances().await;

        while !self.should_quit {
            terminal.draw(|frame| ui::render(frame, self))?;

            tokio::select! {
                    Some(ticker) = rx.recv() => {
                        let _ = self.on_ticker_received(ticker).await;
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
                                if self.circuit_breaker_triggered {
                                    self.logs.push("⚠️ No se puede reanudar: Circuit Breaker activo. Presiona 'R' para resetear.".to_string());
                                } else {
                                    self.is_running = !self.is_running;
                                    let estado = if self.is_running { "REANUDADO" } else { "PAUSADO" };
                                    self.logs.push(format!("⏸️ Estado del motor cambiado a: {}", estado));
                                }
                            }
                            crossterm::event::KeyCode::Char('r') | crossterm::event::KeyCode::Char('R') => {
                                self.circuit_breaker_triggered = false;
                                self.peak_capital = self.initial_amount;
                                self.is_running = true;
                                let msg = "🔄 RESET MANUAL DE RISK MANAGER: Circuit Breaker desactivado y motor REANUDADO.".to_string();
                                self.logs.push(msg.clone());
                                self.conn_logs.push(msg);
                            }
                            crossterm::event::KeyCode::Char('t') | crossterm::event::KeyCode::Char('T') => {
                                self.logs.push("🎯 Presionado 'T': Ráfaga manual con protección de mercado...".to_string());
                                self.execute_protected_burst(false, false).await;
                            }
                            crossterm::event::KeyCode::Char('f') | crossterm::event::KeyCode::Char('F') => {
                                self.logs.push("🧪 Presionado 'F': SIMULANDO FALLO EN PATA 3 PARA DISPARAR ROLLBACK...".to_string());
                                self.execute_protected_burst(true, false).await;
                            }
                            crossterm::event::KeyCode::Char('b') | crossterm::event::KeyCode::Char('B') => {
                                self.sync_exchange_filters().await;
            self.fetch_real_balances().await;
                            }
                            _ => {}
                        }
                    }
                }
        }

        Ok(())
    }

    pub async fn on_ticker_received(
        &mut self,
        ticker: OrderBookTicker,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let symbol_str = ticker.symbol.as_str().to_uppercase();
        let price_str = ticker.ask_price.value().to_string();

        match symbol_str.as_str() {
            "BTCUSDT" => self.ticker_prices[0] = price_str,
            "ETHBTC" => self.ticker_prices[1] = price_str,
            "ETHUSDT" => self.ticker_prices[2] = price_str,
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

        if self.is_running {
            self.cycle_count += 1;

            let eval_result = match &mut self.engine {
                EngineInstance::Testnet(e) => e.tick(self.path.clone(), self.initial_amount),
                EngineInstance::Mock(e) => e.tick(self.path.clone(), self.initial_amount),
            };

            match eval_result {
                Ok(Some(result)) => {
                    self.logs.push(format!(
                        "⚡ [CICLO #{}] ¡OPORTUNIDAD DE MERCADO ENCONTRADA! Beneficio Est.: +{:.4} USDT",
                        self.cycle_count, result.net_profit
                    ));

                    self.execute_protected_burst(false, true).await;
                }
                Ok(None) => {}
                Err(EngineError::InvalidSymbol) => {}
                Err(e) => {
                    self.logs.push(format!(
                        "⚠️ Error en evaluación de ciclo #{}: {:?}",
                        self.cycle_count, e
                    ));
                }
            }
        }

        Ok(())
    }

    pub async fn execute_protected_burst(&mut self, force_leg3_fail: bool, is_auto: bool) {
        if self.circuit_breaker_triggered {
            self.conn_logs.push(
                "🛑 OPERACIÓN BLOQUEADA: Circuit Breaker activo por pérdidas acumuladas."
                    .to_string(),
            );
            return;
        }

        let (in_cooldown, remaining_secs) = self.is_in_cooldown();
        if in_cooldown {
            let msg = format!(
                "⏳ OPERACIÓN BLOQUEADA: Cooldown activo por {}s más.",
                remaining_secs
            );
            self.conn_logs.push(msg.clone());
            self.logs.push(msg);
            return;
        }

        let sizes = match self.calculate_order_sizes() {
            Some(s) => s,
            None => {
                self.conn_logs.push(
                    "⚠️ Cálculo cancelado: Saldo insuficiente o precios no disponibles."
                        .to_string(),
                );
                return;
            }
        };

        let client = match self.rest_client {
            Some(ref c) => c,
            None => {
                self.conn_logs
                    .push("⚠️ Cliente REST no configurado (Modo Mock).".to_string());
                return;
            }
        };

        let initial_cap = self.initial_amount;
        let mut audit_orders: Vec<OrderAudit> = Vec::new();

        let trigger_tag = if is_auto {
            self.auto_trigger_count += 1;
            format!("⚡ TRIGGER AUTOMÁTICO #{}", self.auto_trigger_count)
        } else {
            "🎯 DISPARO MANUAL ('T')".to_string()
        };

        self.conn_logs.push(format!(
            "🚀 {} | Pata1={} BTC | Pata2={} ETH | Pata3={} ETH",
            trigger_tag, sizes.qty1_btc, sizes.qty2_eth, sizes.qty3_eth
        ));

        self.last_auto_burst_timestamp_ms = Storage::get_timestamp_ms();

        // 1. PATA 1: BTCUSDT BUY
        self.conn_logs.push(format!(
            "📡 [1/3] POST /api/v3/order (BTCUSDT BUY {})...",
            sizes.qty1_btc
        ));
        match client
            .place_order(
                "BTCUSDT",
                OrderSide::Buy,
                OrderType::Market,
                &sizes.qty1_btc,
                None,
            )
            .await
        {
            Ok(o1) => {
                self.conn_logs.push(format!(
                    "✅ [1/3] Orden BTCUSDT OK | OrderID: {}",
                    o1.order_id
                ));
                self.executed_orders_count += 1;

                audit_orders.push(OrderAudit {
                    leg: 1,
                    symbol: "BTCUSDT".to_string(),
                    side: "BUY".to_string(),
                    order_type: "MARKET".to_string(),
                    quantity: sizes.qty1_btc.clone(),
                    order_id: Some(o1.order_id),
                    status: "FILLED".to_string(),
                    error_message: None,
                });

                // 2. PATA 2: ETHBTC BUY
                self.conn_logs.push(format!(
                    "📡 [2/3] POST /api/v3/order (ETHBTC BUY {})...",
                    sizes.qty2_eth
                ));
                match client
                    .place_order(
                        "ETHBTC",
                        OrderSide::Buy,
                        OrderType::Market,
                        &sizes.qty2_eth,
                        None,
                    )
                    .await
                {
                    Ok(o2) => {
                        self.conn_logs.push(format!(
                            "✅ [2/3] Orden ETHBTC OK | OrderID: {}",
                            o2.order_id
                        ));
                        self.executed_orders_count += 1;

                        audit_orders.push(OrderAudit {
                            leg: 2,
                            symbol: "ETHBTC".to_string(),
                            side: "BUY".to_string(),
                            order_type: "MARKET".to_string(),
                            quantity: sizes.qty2_eth.clone(),
                            order_id: Some(o2.order_id),
                            status: "FILLED".to_string(),
                            error_message: None,
                        });

                        // 3. PATA 3: ETHUSDT SELL
                        let target_symbol = if force_leg3_fail {
                            "ETHUSDT_FAIL"
                        } else {
                            "ETHUSDT"
                        };

                        if force_leg3_fail {
                            self.conn_logs.push("🧪 [SIMULACIÓN FALLO PATA 3] Intentando orden con símbolo inválido 'ETHUSDT_FAIL'...".to_string());
                        } else {
                            self.conn_logs.push(format!(
                                "📡 [3/3] POST /api/v3/order (ETHUSDT SELL {})...",
                                sizes.qty3_eth
                            ));
                        }

                        match client
                            .place_order(
                                target_symbol,
                                OrderSide::Sell,
                                OrderType::Market,
                                &sizes.qty3_eth,
                                None,
                            )
                            .await
                        {
                            Ok(o3) => {
                                self.conn_logs.push(format!(
                                    "✅ [3/3] Orden ETHUSDT OK | OrderID: {}",
                                    o3.order_id
                                ));
                                self.executed_orders_count += 1;

                                self.logs.push(format!(
                                    "🎉 ¡RÁFAGA EJECUTADA VÍA {} EN BINANCE REAL/TESTNET!",
                                    trigger_tag
                                ));
                                self.sync_exchange_filters().await;
                                self.fetch_real_balances().await;

                                let _ = self.storage.log_audit(&AuditRecord {
                                    timestamp_ms: Storage::get_timestamp_ms(),
                                    cycle_number: self.cycle_count,
                                    event_type: AuditEventType::BurstCompleted,
                                    path_symbol: "BTCUSDT-ETHBTC-ETHUSDT".to_string(),
                                    initial_capital: initial_cap,
                                    final_capital: self.initial_amount,
                                    profit_loss: self.initial_amount - initial_cap,
                                    orders: audit_orders,
                                    notes: format!("Ráfaga completada vía {}", trigger_tag),
                                });
                                self.conn_logs.push("💾 AUDITORÍA: Ráfaga registrada exitosamente en audit_log.jsonl".to_string());
                                self.telegram.notify_burst_completed(
                                    &self.environment,
                                    "BTCUSDT-ETHBTC-ETHUSDT",
                                    &format!("{:+.4}", self.initial_amount - initial_cap),
                                    &self.initial_amount.to_string(),
                                    &trigger_tag,
                                );
                            }
                            Err(e3) => {
                                let err_msg =
                                    format!("❌ FALLO EN PATA 3: {:?}. Activando Rollback...", e3);
                                self.conn_logs.push(err_msg.clone());
                                self.logs.push(err_msg.clone());

                                self.last_rollback_timestamp_ms = Storage::get_timestamp_ms();

                                audit_orders.push(OrderAudit {
                                    leg: 3,
                                    symbol: "ETHUSDT".to_string(),
                                    side: "SELL".to_string(),
                                    order_type: "MARKET".to_string(),
                                    quantity: sizes.qty3_eth.clone(),
                                    order_id: None,
                                    status: "FAILED".to_string(),
                                    error_message: Some(format!("{:?}", e3)),
                                });

                                match client
                                    .place_order(
                                        "ETHUSDT",
                                        OrderSide::Sell,
                                        OrderType::Market,
                                        &sizes.qty2_eth,
                                        None,
                                    )
                                    .await
                                {
                                    Ok(rb) => {
                                        let msg = format!(
                                            "🛡️ ROLLBACK EXITOSO | ETHUSDT SELL OK | OrderID: {}",
                                            rb.order_id
                                        );
                                        self.conn_logs.push(msg.clone());
                                        self.logs.push(msg);

                                        self.executed_orders_count += 1;
                                        self.rollback_count += 1;

                                        audit_orders.push(OrderAudit {
                                            leg: 4,
                                            symbol: "ETHUSDT".to_string(),
                                            side: "SELL_ROLLBACK".to_string(),
                                            order_type: "MARKET".to_string(),
                                            quantity: sizes.qty2_eth.clone(),
                                            order_id: Some(rb.order_id),
                                            status: "ROLLBACK_FILLED".to_string(),
                                            error_message: None,
                                        });
                                    }
                                    Err(rb_err) => {
                                        let msg = format!(
                                            "💥 ERROR CRÍTICO EN ROLLBACK ETHUSDT: {:?}",
                                            rb_err
                                        );
                                        self.conn_logs.push(msg.clone());
                                        self.logs.push(msg);
                                    }
                                }
                                self.sync_exchange_filters().await;
                                self.fetch_real_balances().await;

                                let _ = self.storage.log_audit(&AuditRecord {
                                    timestamp_ms: Storage::get_timestamp_ms(),
                                    cycle_number: self.cycle_count,
                                    event_type: AuditEventType::EmergencyRollback,
                                    path_symbol: "BTCUSDT-ETHBTC-ETHUSDT".to_string(),
                                    initial_capital: initial_cap,
                                    final_capital: self.initial_amount,
                                    profit_loss: self.initial_amount - initial_cap,
                                    orders: audit_orders,
                                    notes: format!("Rollback Pata 3 vía {}: {:?}", trigger_tag, e3),
                                });
                                self.conn_logs.push(
                                    "💾 AUDITORÍA: Rollback Pata 3 registrado en audit_log.jsonl"
                                        .to_string(),
                                );
                            }
                        }
                    }
                    Err(e2) => {
                        let err_msg = format!(
                            "❌ FALLO EN PATA 2 (ETHBTC): {:?}. Activando Rollback...",
                            e2
                        );
                        self.conn_logs.push(err_msg.clone());
                        self.logs.push(err_msg.clone());

                        self.last_rollback_timestamp_ms = Storage::get_timestamp_ms();

                        audit_orders.push(OrderAudit {
                            leg: 2,
                            symbol: "ETHBTC".to_string(),
                            side: "BUY".to_string(),
                            order_type: "MARKET".to_string(),
                            quantity: sizes.qty2_eth.clone(),
                            order_id: None,
                            status: "FAILED".to_string(),
                            error_message: Some(format!("{:?}", e2)),
                        });

                        match client
                            .place_order(
                                "BTCUSDT",
                                OrderSide::Sell,
                                OrderType::Market,
                                &sizes.qty1_btc,
                                None,
                            )
                            .await
                        {
                            Ok(rb) => {
                                let msg = format!(
                                    "🛡️ ROLLBACK EXITOSO | BTCUSDT SELL OK | OrderID: {}",
                                    rb.order_id
                                );
                                self.conn_logs.push(msg.clone());
                                self.logs.push(msg);

                                self.executed_orders_count += 1;
                                self.rollback_count += 1;

                                audit_orders.push(OrderAudit {
                                    leg: 4,
                                    symbol: "BTCUSDT".to_string(),
                                    side: "SELL_ROLLBACK".to_string(),
                                    order_type: "MARKET".to_string(),
                                    quantity: sizes.qty1_btc.clone(),
                                    order_id: Some(rb.order_id),
                                    status: "ROLLBACK_FILLED".to_string(),
                                    error_message: None,
                                });
                            }
                            Err(rb_err) => {
                                let msg =
                                    format!("💥 ERROR CRÍTICO EN ROLLBACK BTCUSDT: {:?}", rb_err);
                                self.conn_logs.push(msg.clone());
                                self.logs.push(msg);
                            }
                        }
                        self.sync_exchange_filters().await;
                        self.fetch_real_balances().await;

                        let _ = self.storage.log_audit(&AuditRecord {
                            timestamp_ms: Storage::get_timestamp_ms(),
                            cycle_number: self.cycle_count,
                            event_type: AuditEventType::EmergencyRollback,
                            path_symbol: "BTCUSDT-ETHBTC-ETHUSDT".to_string(),
                            initial_capital: initial_cap,
                            final_capital: self.initial_amount,
                            profit_loss: self.initial_amount - initial_cap,
                            orders: audit_orders,
                            notes: format!("Rollback Pata 2 vía {}: {:?}", trigger_tag, e2),
                        });
                        self.conn_logs.push(
                            "💾 AUDITORÍA: Rollback Pata 2 registrado en audit_log.jsonl"
                                .to_string(),
                        );
                    }
                }
            }
            Err(e1) => {
                let msg = format!(
                    "❌ FALLO EN PATA 1 (BTCUSDT): {:?}. Sin posición tomada.",
                    e1
                );
                self.conn_logs.push(msg.clone());
                self.logs.push(msg);

                audit_orders.push(OrderAudit {
                    leg: 1,
                    symbol: "BTCUSDT".to_string(),
                    side: "BUY".to_string(),
                    order_type: "MARKET".to_string(),
                    quantity: sizes.qty1_btc.clone(),
                    order_id: None,
                    status: "FAILED".to_string(),
                    error_message: Some(format!("{:?}", e1)),
                });

                let _ = self.storage.log_audit(&AuditRecord {
                    timestamp_ms: Storage::get_timestamp_ms(),
                    cycle_number: self.cycle_count,
                    event_type: AuditEventType::FailedExecution,
                    path_symbol: "BTCUSDT-ETHBTC-ETHUSDT".to_string(),
                    initial_capital: initial_cap,
                    final_capital: self.initial_amount,
                    profit_loss: dec!(0.0),
                    orders: audit_orders,
                    notes: format!("Fallo Pata 1 vía {}: {:?}", trigger_tag, e1),
                });
                self.conn_logs.push(
                    "💾 AUDITORÍA: Fallo en Pata 1 registrado en audit_log.jsonl".to_string(),
                );
            }
        }
    }
}
