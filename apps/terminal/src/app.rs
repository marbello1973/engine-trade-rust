use common::error::EngineError;
use crossterm::event::EventStream;
use engine::startup::EngineInstance;
use exchange::{BinanceRestClient, OrderBookTicker, OrderSide, OrderType};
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

pub struct App {
    pub engine: EngineInstance,
    pub path: ArbitragePath,
    pub initial_amount: Decimal,
    pub cycle_count: u64,
    pub is_running: bool,
    pub should_quit: bool,
    pub accumulated_profit: Decimal,
    pub executed_orders_count: u64,
    pub rollback_count: u64,
    pub ticker_prices: [String; 3],
    pub logs: Vec<String>,
    pub conn_logs: Vec<String>,
    pub ws_status: String,
    pub environment: String,
    pub rest_client: Option<BinanceRestClient>,
    pub taker_fee_rate: Decimal,
    pub storage: Storage,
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

        let rest_client = if environment.to_lowercase().contains("testnet")
            || environment.to_lowercase().contains("live")
        {
            Some(BinanceRestClient::new(
                config.binance.api_key.clone(),
                config.binance.secret_key.clone(),
                config.binance.rest_url.clone(),
            ))
        } else {
            None
        };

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
            notes: "Inicio de sesión del motor de arbitraje y auditoría".to_string(),
        });

        Ok(Self {
            engine,
            path,
            initial_amount,
            cycle_count: 0,
            is_running: true,
            should_quit: false,
            accumulated_profit: dec!(0.0),
            executed_orders_count: 0,
            rollback_count: 0,
            ticker_prices: ["0.00".to_string(), "0.00".to_string(), "0.00".to_string()],
            logs: vec!["Motor conectado. Escuchando mercado... [Teclas: 'T' Normal | 'F' Simular Fallo Pata 3 | 'B' Saldo]".to_string()],
            conn_logs: vec![
                "Conexión WS establecida con stream.testnet.binance.vision".to_string(),
                "Escuchando streams: btcusdt, ethbtc, ethusdt @bookTicker".to_string(),
                "💾 Módulo de Auditoría Persistente: ACTIVO (audit_log.jsonl)".to_string(),
                if rest_client.is_some() {
                    "Cliente REST HMAC-SHA256: CONECTADO | MODO PROTECCIÓN ROLLBACK Y AUDITORÍA".to_string()
                } else {
                    "Cliente REST HMAC-SHA256: DESACTIVADO (Modo Mock)".to_string()
                },
            ],
            ws_status: "CONECTADO".to_string(),
            environment,
            rest_client,
            taker_fee_rate,
            storage,
        })
    }

    pub fn calculate_order_sizes(&self) -> Option<DynamicOrderSizes> {
        let btcusdt_ask = Decimal::from_str_exact(&self.ticker_prices[0]).ok()?;
        let ethbtc_ask = Decimal::from_str_exact(&self.ticker_prices[1]).ok()?;

        if btcusdt_ask <= dec!(0.0) || ethbtc_ask <= dec!(0.0) {
            return None;
        }

        let btc_raw = self.initial_amount / btcusdt_ask;
        let qty1_btc = btc_raw.round_dp_with_strategy(5, RoundingStrategy::ToZero);

        if (qty1_btc * btcusdt_ask) < dec!(5.0) {
            return None;
        }

        let net_btc = qty1_btc * (dec!(1.0) - self.taker_fee_rate);
        let eth_raw = net_btc / ethbtc_ask;
        let qty2_eth = eth_raw.round_dp_with_strategy(4, RoundingStrategy::ToZero);

        if qty2_eth <= dec!(0.0) {
            return None;
        }

        let net_eth = qty2_eth * (dec!(1.0) - self.taker_fee_rate);
        let qty3_eth = net_eth.round_dp_with_strategy(4, RoundingStrategy::ToZero);

        if qty3_eth <= dec!(0.0) {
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

                    if usdt_free > dec!(0.0) {
                        self.initial_amount = usdt_free;
                    }

                    let msg = format!(
                        "💰 Saldos Reales Testnet -> USDT: {:.2} | BTC: {:.6} | ETH: {:.4}",
                        usdt_free, btc_free, eth_free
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
                            self.should_quit = true;
                        }
                        crossterm::event::KeyCode::Char('p') | crossterm::event::KeyCode::Char('P') => {
                            self.is_running = !self.is_running;
                            let estado = if self.is_running { "REANUDADO" } else { "PAUSADO" };
                            self.logs.push(format!("⏸️ Estado del motor cambiado a: {}", estado));
                        }
                        crossterm::event::KeyCode::Char('t') | crossterm::event::KeyCode::Char('T') => {
                            self.logs.push("🎯 Presionado 'T': Ráfaga normal con protección y auditoría...".to_string());
                            self.execute_protected_burst(false).await;
                        }
                        crossterm::event::KeyCode::Char('f') | crossterm::event::KeyCode::Char('F') => {
                            self.logs.push("🧪 Presionado 'F': SIMULANDO FALLO EN PATA 3 PARA DISPARAR ROLLBACK...".to_string());
                            self.execute_protected_burst(true).await;
                        }
                        crossterm::event::KeyCode::Char('b') | crossterm::event::KeyCode::Char('B') => {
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
                        "⚡ [CICLO #{}] ¡OPORTUNIDAD ENCONTRADA! Beneficio Est.: +{:.4} USDT",
                        self.cycle_count, result.net_profit
                    ));
                    self.execute_protected_burst(false).await;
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

    pub async fn execute_protected_burst(&mut self, force_leg3_fail: bool) {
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

        self.conn_logs.push(format!(
            "🚀 RÁFAGA AUDITADA: Pata1={} BTC | Pata2={} ETH | Pata3={} ETH",
            sizes.qty1_btc, sizes.qty2_eth, sizes.qty3_eth
        ));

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

                                audit_orders.push(OrderAudit {
                                    leg: 3,
                                    symbol: "ETHUSDT".to_string(),
                                    side: "SELL".to_string(),
                                    order_type: "MARKET".to_string(),
                                    quantity: sizes.qty3_eth.clone(),
                                    order_id: Some(o3.order_id),
                                    status: "FILLED".to_string(),
                                    error_message: None,
                                });

                                self.logs.push(
                                    "🎉 ¡RÁFAGA COMPLETADA CON ÉXITO EN BINANCE TESTNET!"
                                        .to_string(),
                                );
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
                                    notes: "Ráfaga completada con éxito".to_string(),
                                });
                                self.conn_logs.push("💾 AUDITORÍA: Ráfaga registrada exitosamente en audit_log.jsonl".to_string());
                            }
                            Err(e3) => {
                                let err_msg =
                                    format!("❌ FALLO EN PATA 3: {:?}. Activando Rollback...", e3);
                                self.conn_logs.push(err_msg.clone());
                                self.logs.push(err_msg.clone());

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
                                    notes: format!(
                                        "Rollback ejecutado por fallo en Pata 3: {:?}",
                                        e3
                                    ),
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
                            notes: format!("Rollback ejecutado por fallo en Pata 2: {:?}", e2),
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
                    notes: format!("Fallo en Pata 1: {:?}", e1),
                });
                self.conn_logs.push(
                    "💾 AUDITORÍA: Fallo en Pata 1 registrado en audit_log.jsonl".to_string(),
                );
            }
        }
    }
}
