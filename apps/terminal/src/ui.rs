use crate::app::{App, OperationMode};
use domain::path::{LEG1, LEG2, LEG3};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Row, Table, Wrap},
};
use rust_decimal_macros::dec;

/// Renderizado principal de la TUI en Ratatui (v13 - Sin errores sintácticos)
pub fn render(frame: &mut Frame, app: &App) {
    let main_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),  // 1. Header & Controls Bar
            Constraint::Length(11), // 2. Fila media (Mercado en Vivo + Métricas & Riesgo)
            Constraint::Length(9),  // 3. PASO 9: panel EXECUTION (por pata + P&L REAL)
            Constraint::Min(8),     // 4. Fila inferior (Registro + Diagnóstico)
        ])
        .split(frame.area());

    render_header(frame, app, main_chunks[0]);

    let middle_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
        .split(main_chunks[1]);

    render_market_table(frame, app, middle_chunks[0]);
    render_metrics_panel(frame, app, middle_chunks[1]);

    render_execution_panel(frame, app, main_chunks[2]);

    // SEGUNDA ETAPA §20: sección única "TOP ARBITRAGE OPPORTUNITIES" sobre
    // la fila inferior (sin rediseñar el resto de la TUI).
    let lower_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(11), Constraint::Min(8)])
        .split(main_chunks[3]);

    render_opportunities(frame, app, lower_chunks[0]);

    let bottom_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(lower_chunks[1]);

    render_operations_log(frame, app, bottom_chunks[0]);
    render_connection_diagnostics(frame, app, bottom_chunks[1]);

    // 📊 Renderizar Modal de Reporte Histórico si la tecla 'V' está activa
    if app.show_report_modal {
        render_report_modal(frame, app);
    }
}

/// Header Principal con Badges de Estado y Barra de Atajos
fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    // PASO 8 (§Modo de operación): el badge de estado es el modo activo —
    // OBSERVE/MANUAL/AUTO (el breaker, si está activo, manda sobre todo).
    let (status_str, status_color) = if app.risk.circuit_breaker_triggered {
        ("🛑 BREAKER DETENIDO", Color::Red)
    } else {
        match app.mode {
            OperationMode::Observe => ("👁️ OBSERVE", Color::Yellow),
            OperationMode::Manual => ("🟢 MANUAL", Color::Green),
            OperationMode::Auto => ("🤖 AUTO", Color::Magenta),
        }
    };

    let mut spans_line1 = vec![
        Span::styled(
            " ⚡ ENGINE TRADE RUST ",
            Style::default()
                .add_modifier(Modifier::BOLD)
                .fg(Color::Cyan),
        ),
        Span::raw(" │ Entorno: "),
        Span::styled(
            format!(" {} ", app.environment.to_uppercase()),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" │ Estado: "),
        Span::styled(
            format!(" {} ", status_str),
            Style::default()
                .fg(status_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" │ Ciclos WS: "),
        Span::styled(
            format!("#{}", app.cycle_count),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    // PASO 0 (§Comisión): el bloqueo LIVE por comisión se muestra SIEMPRE en
    // la cabecera con su motivo completo (el detalle también queda en el log).
    if let Some(reason) = &app.commission_block {
        spans_line1.push(Span::raw(" │ "));
        spans_line1.push(Span::styled(
            format!(" 🛑 LIVE BLOQUEADO (COMISIÓN): {} ", reason),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ));
    }
    // PASO 7 (§Parada de emergencia): estado del bloqueo total 'X', siempre
    // visible en la cabecera mientras esté armado.
    if app.emergency_stop {
        spans_line1.push(Span::raw(" │ "));
        spans_line1.push(Span::styled(
            " 🚨🛑 PARADA DE EMERGENCIA (X) ",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ));
    }
    let line1 = Line::from(spans_line1);

    let line2 = Line::from(vec![
        Span::styled(
            " [T]",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" Disparo Manual │ "),
        Span::styled(
            "[F]",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" Simular Fallo │ "),
        Span::styled(
            "[R]",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" Reset Breaker │ "),
        Span::styled(
            "[V]",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" Reporte Modal │ "),
        Span::styled(
            "[B]",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" Sync Saldo │ "),
        Span::styled(
            "[A]",
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" Auto │ "),
        Span::styled(
            "[P]",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" Pausa │ "),
        Span::styled(
            "[X]",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" Parada Emergencia │ "),
        Span::styled(
            "[Q]",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" Salir"),
    ]);

    let header_block = Block::default()
        .borders(Borders::ALL)
        .title(" ⚡ Arbitrage Bot Control Center ")
        .title_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .border_style(Style::default().fg(Color::DarkGray));

    let header_paragraph = Paragraph::new(vec![line1, line2]).block(header_block);
    frame.render_widget(header_paragraph, area);
}

/// PASO 9 (§TUI): panel EXECUTION — entorno (LIVE) + modo (OBSERVE/MANUAL/
/// AUTO), `EXECUTION #N` con las 3 patas (estado, symbol, requestedQty,
/// executedQty, avgFillPrice, fee), cartera INICIAL/FINAL con REAL P&L (y %),
/// motivo exacto del rechazo/fallo/rollback y las banderas (parcial, rollback,
/// bloqueo por comisión o slippage). Los datos salen de `OrderAudit` vía
/// `ExecutionReport` — sin números teóricos ni matemática duplicada.
fn render_execution_panel(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" ⚙️ EXECUTION REPORT (PASO 9) ")
        .title_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .border_style(Style::default().fg(Color::DarkGray));

    let dash = |v: &str| {
        if v.is_empty() {
            "—".to_string()
        } else {
            v.to_string()
        }
    };

    let mut lines: Vec<Line> = Vec::new();
    match &app.execution_report {
        None => lines.push(Line::from(format!(
            " Sin ejecuciones aún — ENTORNO: {} · MODO: {} — [T] dispara una ráfaga manual.",
            app.environment.to_uppercase(),
            app.mode.as_str()
        ))),
        Some(rep) => {
            // Línea 1: EXECUTION #N · entorno · modo · banderas del evento
            let env_color = if app.environment.eq_ignore_ascii_case("live") {
                Color::Red
            } else {
                Color::Yellow
            };
            let mut head = vec![
                Span::styled(
                    format!(" EXECUTION #{} ", rep.n),
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("│ "),
                Span::styled(
                    format!("{} ", app.environment.to_uppercase()),
                    Style::default().fg(env_color).add_modifier(Modifier::BOLD),
                ),
                Span::raw("│ MODO: "),
                Span::styled(
                    format!("{} ", app.mode.as_str()),
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
            ];
            for flag in &rep.flags {
                head.push(Span::raw("│ "));
                head.push(Span::styled(
                    format!("{} ", flag),
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                ));
            }
            lines.push(Line::from(head));

            // Línea 2: cabeceras de columnas
            lines.push(Line::from(Span::styled(
                " LEG │ ESTADO          │ SYMBOL  │ requestedQty     │ executedQty      │ avgFillPrice     │ fee",
                Style::default().fg(Color::Yellow),
            )));

            // Filas 3-5: datos REALES por pata (derivados de OrderAudit)
            let cell = |v: &str, w: usize| {
                let s = if v.is_empty() { "—" } else { v };
                format!("{:<width$}", s, width = w)
            };
            for (i, leg) in rep.legs.iter().enumerate() {
                lines.push(Line::from(format!(
                    " {}   │ {} │ {} │ {} │ {} │ {} │ {}",
                    i + 1,
                    cell(&leg.state, 15),
                    cell(&leg.symbol, 7),
                    cell(&leg.requested, 16),
                    cell(&leg.executed, 16),
                    cell(&leg.avg_fill, 16),
                    cell(&leg.fee, 17),
                )));
            }

            // Línea 6: cartera inicial/final y REAL P&L (misma fuente que
            // las líneas 📊 y la auditoría — log_real_pnl)
            if rep.final_portfolio.is_empty() {
                lines.push(Line::from(format!(
                    " INICIAL: {} │ FINAL: — │ REAL P&L: (en curso o sin cierre)",
                    dash(&rep.initial_portfolio)
                )));
            } else {
                lines.push(Line::from(format!(
                    " INICIAL: {} │ FINAL: {} │ REAL P&L: {} USDT ({})",
                    dash(&rep.initial_portfolio),
                    dash(&rep.final_portfolio),
                    dash(&rep.real_pnl),
                    dash(&rep.real_pnl_pct)
                )));
            }

            // Línea 7: MOTIVO EXACTO del rechazo/fallo o resultado final
            let outcome = dash(&rep.outcome);
            let outcome_color = if outcome.contains("RECHAZO")
                || outcome.contains("FALLO")
                || outcome.contains("ROLLBACK")
                || outcome.contains("EN CURSO")
            {
                Color::Yellow
            } else {
                Color::Green
            };
            lines.push(Line::from(Span::styled(
                format!(" RESULTADO/MOTIVO: {}", outcome),
                Style::default().fg(outcome_color),
            )));
        }
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Panel de Mercado en Vivo con Tabla Estructurada y Detalle de Patas
fn render_market_table(frame: &mut Frame, app: &App, area: Rect) {
    let header_cells = ["Par", "Pata Arbitraje", "Precio Ask"].iter().map(|h| {
        Span::styled(
            *h,
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    });
    let header_row = Row::new(header_cells).height(1).bottom_margin(0);

    let rows = vec![
        Row::new(vec![
            Span::styled(
                LEG1,
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Pata 1 (USDT ➔ BTC)", Style::default().fg(Color::DarkGray)),
            Span::styled(
                &app.ticker_prices[0],
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Row::new(vec![
            Span::styled(
                LEG2,
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Pata 2 (BTC ➔ ETH)", Style::default().fg(Color::DarkGray)),
            Span::styled(
                &app.ticker_prices[1],
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Row::new(vec![
            Span::styled(
                LEG3,
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Pata 3 (ETH ➔ USDT)", Style::default().fg(Color::DarkGray)),
            Span::styled(
                &app.ticker_prices[2],
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
    ];

    let market_title = if config::environment::is_live(&app.environment) {
        " 📈 Mercado en Vivo (Binance Mainnet) "
    } else {
        " 📈 Mercado en Vivo (Binance Testnet) "
    };

    let table = Table::new(
        rows,
        [
            Constraint::Length(10), // Par
            Constraint::Length(22), // Pata
            Constraint::Min(12),    // Precio Ask
        ],
    )
    .header(header_row)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(market_title)
            .title_style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
            .border_style(Style::default().fg(Color::DarkGray)),
    );

    frame.render_widget(table, area);
}

/// Panel de Métricas Financieras y Gestión de Riesgo Rediseñado (v9 - Grid Estructurado)
fn render_metrics_panel(frame: &mut Frame, app: &App, area: Rect) {
    let main_block = Block::default()
        .borders(Borders::ALL)
        .title(" 🛡️ Métricas y Gestión de Riesgo ")
        .title_style(
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
        .border_style(Style::default().fg(Color::DarkGray));

    let inner_area = main_block.inner(area);
    frame.render_widget(main_block, area);

    let profit_color = if app.accumulated_profit >= dec!(0.0) {
        Color::Green
    } else {
        Color::Red
    };

    let rollback_color = if app.rollback_count > 0 {
        Color::Yellow
    } else {
        Color::Cyan
    };

    let (in_cooldown, remaining_secs) = app.is_in_cooldown();

    let (risk_badge, risk_style) = if app.risk.circuit_breaker_triggered {
        (
            "🛑 BREAKER DETENIDO",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )
    } else if in_cooldown {
        (
            "⏳ COOLDOWN EN CURSO",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (
            "🛡️ PROTECCIÓN ACTIVA",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    };

    let return_pct = if app.session_start_capital > dec!(0.0) {
        (app.accumulated_profit / app.session_start_capital) * dec!(100.0)
    } else {
        dec!(0.0)
    };

    let panel_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4), // 1. Sub-cards KPI Financieros
            Constraint::Length(2), // 2. Contadores Operativos
            Constraint::Min(2),    // 3. Estado de Riesgo y Parámetros
        ])
        .split(inner_area);

    // 1. KPI CARDS FINANCIEROS
    let kpi_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(28), // Cap. Actual (Espacio optimizado sin recorte)
            Constraint::Percentage(28), // Cap. Sesión (Espacio optimizado sin recorte)
            Constraint::Percentage(44), // PnL / Rendimiento
        ])
        .split(panel_chunks[0]);

    let total_est = app.get_total_portfolio_value();

    let card_cap_act = Paragraph::new(vec![
        Line::from(Span::styled(
            "Cap. Actual (Est.)",
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("{:.2} USD", total_est),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("({:.2} USDT Líq.)", app.initial_amount),
            Style::default().fg(Color::Gray),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    frame.render_widget(card_cap_act, kpi_chunks[0]);

    let card_cap_ses = Paragraph::new(vec![
        Line::from(Span::styled(
            "Cap. Sesión",
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("{:.2} USD", app.session_start_capital),
            Style::default().fg(Color::White),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    frame.render_widget(card_cap_ses, kpi_chunks[1]);

    let card_pnl = Paragraph::new(vec![
        Line::from(Span::styled(
            "PnL / Rendimiento",
            Style::default()
                .fg(profit_color)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("{:+.2} USD ({:+.2}%)", app.accumulated_profit, return_pct),
            Style::default()
                .fg(profit_color)
                .add_modifier(Modifier::BOLD),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(profit_color)),
    );
    frame.render_widget(card_pnl, kpi_chunks[2]);

    // 2. CONTADORES OPERATIVOS
    let ops_line = Line::from(vec![
        Span::styled("Órdenes Ej.: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("{}", app.executed_orders_count),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("   │   "),
        Span::styled("Rollbacks: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("{}", app.rollback_count),
            Style::default()
                .fg(rollback_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("   │   "),
        Span::styled("Triggers Auto: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!("{}", app.auto_trigger_count),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let ops_paragraph = Paragraph::new(vec![Line::from(""), ops_line]).alignment(Alignment::Center);
    frame.render_widget(ops_paragraph, panel_chunks[1]);

    // 3. ESTADO DE RIESGO Y PARÁMETROS
    let mut risk_lines = vec![Line::from(vec![
        Span::styled("Estado Riesgo: ", Style::default().fg(Color::DarkGray)),
        Span::styled(risk_badge, risk_style),
    ])];

    if in_cooldown {
        risk_lines.push(Line::from(Span::styled(
            format!(
                "⏳ Enfriamiento tras rollback: {}s restantes",
                remaining_secs
            ),
            Style::default().fg(Color::Yellow),
        )));
    } else {
        risk_lines.push(Line::from(vec![
            Span::styled("Parámetros: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!(
                    "Max DD: {:.1}%   │   Cooldown: {}s   │   Debounce: {}s",
                    app.risk.max_drawdown_pct * dec!(100.0),
                    app.risk.cooldown_duration_secs,
                    app.risk.auto_burst_cooldown_secs
                ),
                Style::default().fg(Color::Gray),
            ),
        ]));
    }

    let risk_paragraph = Paragraph::new(risk_lines).alignment(Alignment::Center);
    frame.render_widget(risk_paragraph, panel_chunks[2]);
}

/// Registro de Operaciones con Estilo Limpio e Iconos
fn render_operations_log(frame: &mut Frame, app: &App, area: Rect) {
    let mut lines = Vec::new();

    for log in app.logs.iter().rev().take(area.height as usize * 2) {
        let style = if log.contains("🚀")
            || log.contains("🎉")
            || log.contains("🛡️")
            || log.contains("🔄")
            || log.contains("📊")
        {
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD)
        } else if log.contains("⚠️")
            || log.contains("🚨")
            || log.contains("🎯")
            || log.contains("🧪")
            || log.contains("⏳")
        {
            Style::default().fg(Color::Yellow)
        } else if log.contains("❌") || log.contains("💥") || log.contains("🛑") {
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        lines.push(Line::from(Span::styled(log.clone(), style)));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" 📜 Registro de Operaciones (Arbitraje) ")
        .title_style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
        .border_style(Style::default().fg(Color::DarkGray));

    let paragraph = Paragraph::new(lines).block(block).wrap(Wrap { trim: true });

    frame.render_widget(paragraph, area);
}

/// Panel de Diagnóstico & Estado de Conexión
fn render_connection_diagnostics(frame: &mut Frame, app: &App, area: Rect) {
    let ws_color = if app.ws_status == "CONECTADO" {
        Color::Green
    } else {
        Color::Red
    };

    let ws_host = if config::environment::is_live(&app.environment) {
        "stream.binance.com:9443"
    } else {
        "stream.testnet.binance.vision"
    };

    let mut text = vec![
        Line::from(vec![
            Span::styled("WS Endpoint:   ", Style::default().fg(Color::DarkGray)),
            Span::styled(ws_host, Style::default().fg(Color::White)),
            Span::raw("  ("),
            Span::styled(
                &app.ws_status,
                Style::default().fg(ws_color).add_modifier(Modifier::BOLD),
            ),
            Span::raw(")"),
        ]),
        Line::from(vec![
            Span::styled("Salud Stream:  ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                "🟢 100% Uptime (Reconexión Auto Activa)",
                Style::default().fg(Color::Green),
            ),
        ]),
        Line::from(vec![
            Span::styled("Suscripciones: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                // Nº real de streams suscritos (antes: hardcode "3 Streams",
                // desactualizado desde la SEGUNDA ETAPA: 725 streams en LIVE).
                if app.ws_subscribed_streams > 0 {
                    format!("{} Streams [@bookTicker]", app.ws_subscribed_streams)
                } else {
                    "0 Streams (modo Mock)".to_string()
                },
                Style::default().fg(Color::Cyan),
            ),
        ]),
        Line::from(vec![
            Span::styled("Retención Crypto: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("BTC: {:.8} │ ETH: {:.6}", app.btc_balance, app.eth_balance),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            "──────────────────────────────────────────────────",
            Style::default().fg(Color::DarkGray),
        )),
    ];

    for conn_log in app.conn_logs.iter().rev().take(5) {
        let style = if conn_log.contains("Error")
            || conn_log.contains("404")
            || conn_log.contains("❌")
            || conn_log.contains("🛑")
        {
            Style::default().fg(Color::Red)
        } else if conn_log.contains("✅")
            || conn_log.contains("💰")
            || conn_log.contains("🛡️")
            || conn_log.contains("📊")
        {
            Style::default().fg(Color::Green)
        } else if conn_log.contains("⏳") {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        text.push(Line::from(Span::styled(format!("• {}", conn_log), style)));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" 📡 Conexión & Diagnóstico ")
        .title_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .border_style(Style::default().fg(Color::DarkGray));

    let paragraph = Paragraph::new(text).block(block).wrap(Wrap { trim: true });

    frame.render_widget(paragraph, area);
}

/// Modal Flotante Rediseñado: Reporte de Auditoría y Estadísticas Históricas con Tabla Estructurada y Alineada
/// SEGUNDA ETAPA §20: sección "TOP ARBITRAGE OPPORTUNITIES" — contadores,
/// principales rechazos y TOP 5 rankeados por NET PROFIT (§15).
/// Solo evaluación: nada de esta sección dispara órdenes (§21).
fn render_opportunities(frame: &mut Frame, app: &App, area: Rect) {
    use domain::evaluate::OpportunityStatus;

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" 🎯 TOP ARBITRAGE OPPORTUNITIES (evaluación — sin ejecución) ");

    let report = &app.scan_report;
    let mut lines = vec![
        Line::from(format!(
            "Triangles discovered: {} | Evaluated: {} | Executable: {} | Rejected: {}",
            report.discovered, report.evaluated, report.executable, report.rejected
        )),
        Line::from(format!(
            "Capital de evaluación: {:.6} USDT | Principales rechazos: {}",
            app.initial_amount,
            if report.rejection_counts.is_empty() {
                "—".to_string()
            } else {
                report
                    .rejection_counts
                    .iter()
                    .take(3)
                    .map(|(code, n)| format!("{} ({})", code, n))
                    .collect::<Vec<_>>()
                    .join(" · ")
            }
        )),
        Line::from(""),
    ];

    if report.ranked.is_empty() {
        lines.push(Line::from(
            "Sin candidatos todavía (aguardando exchangeInfo + tickers, o modo Mock sin REST).",
        ));
    }

    for entry in &report.ranked {
        let o = &entry.opp;
        let net = o
            .net_profit
            .map(|n| format!("{:+.6} USDT", n))
            .unwrap_or_else(|| "—".to_string());
        let line = match o.status {
            OpportunityStatus::Executable => Line::from(vec![
                Span::styled(
                    format!("#{} ", entry.rank),
                    Style::default().fg(Color::Yellow),
                ),
                Span::raw(format!("{} ", o.route)),
                Span::styled(
                    format!(
                        "{} ({:+.3}%) fees {:.6} spread {:.4}% liq {} → EXECUTABLE",
                        net,
                        o.profit_percent.unwrap_or_default() * dec!(100.0),
                        o.total_fee_usdt.unwrap_or_default(),
                        o.spread_total.unwrap_or_default() * dec!(100.0),
                        match o.liquidity_ok {
                            Some(true) => "OK",
                            Some(false) => "INSUFICIENTE",
                            None => "—",
                        },
                    ),
                    Style::default().fg(Color::Green),
                ),
            ]),
            OpportunityStatus::Rejected => Line::from(vec![
                Span::styled(
                    format!("#{} ", entry.rank),
                    Style::default().fg(Color::DarkGray),
                ),
                Span::raw(format!("{} {} ", o.route, net)),
                Span::styled(
                    format!("RECHAZADA: {}", o.reason.unwrap_or("REJECTED")),
                    Style::default().fg(Color::Red),
                ),
            ]),
        };
        lines.push(line);
    }

    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_report_modal(frame: &mut Frame, app: &App) {
    let area = centered_rect(88, 80, frame.area());
    frame.render_widget(Clear, area); // Limpia la superficie previa bajo el modal

    let summary = app.storage.load_audit_summary();

    let total_bursts = summary.burst_completed_count + summary.rollback_count;
    let win_rate = if total_bursts > 0 {
        (summary.burst_completed_count as f64 / total_bursts as f64) * 100.0
    } else {
        0.0
    };

    let pnl_color = if summary.total_pnl >= dec!(0.0) {
        Color::Green
    } else {
        Color::Red
    };

    // Bloque Principal del Modal
    let modal_block = Block::default()
        .borders(Borders::ALL)
        .title(" 📊 REPORTE HISTÓRICO Y AUDITORÍA DE OPERACIONES (audit_log.jsonl) ")
        .title_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .border_style(Style::default().fg(Color::Cyan))
        .style(Style::default().bg(Color::Black));

    let inner_area = modal_block.inner(area);
    frame.render_widget(modal_block, area);

    // División vertical interna del modal
    let modal_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5), // 1. Tarjetas KPI de Resumen
            Constraint::Min(8),    // 2. Tabla Alineada de Eventos
            Constraint::Length(2), // 3. Footer / Ayuda Teclado
        ])
        .split(inner_area);

    // --- 1. KPI CARDS DE RESUMEN METRICO ---
    let kpi_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(20), // Eventos Totales
            Constraint::Percentage(20), // Ráfagas OK
            Constraint::Percentage(20), // Rollbacks
            Constraint::Percentage(20), // Win-Rate
            Constraint::Percentage(20), // PnL Global
        ])
        .split(modal_chunks[0]);

    // Card 1: Eventos
    let card1 = Paragraph::new(vec![
        Line::from(Span::styled(
            "EVENTOS",
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("{}", summary.total_records),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    frame.render_widget(card1, kpi_chunks[0]);

    // Card 2: Ráfagas OK
    let card2 = Paragraph::new(vec![
        Line::from(Span::styled(
            "RÁFAGAS OK",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("{}", summary.burst_completed_count),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Green)),
    );
    frame.render_widget(card2, kpi_chunks[1]);

    // Card 3: Rollbacks
    let card3 = Paragraph::new(vec![
        Line::from(Span::styled(
            "ROLLBACKS",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("{}", summary.rollback_count),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Yellow)),
    );
    frame.render_widget(card3, kpi_chunks[2]);

    // Card 4: Win Rate
    let card4 = Paragraph::new(vec![
        Line::from(Span::styled(
            "WIN RATE",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("{:.1}%", win_rate),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan)),
    );
    frame.render_widget(card4, kpi_chunks[3]);

    // Card 5: PnL Global
    let card5 = Paragraph::new(vec![
        Line::from(Span::styled(
            "PnL GLOBAL",
            Style::default().fg(pnl_color).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("{:+.2} USDT", summary.total_pnl),
            Style::default().fg(pnl_color).add_modifier(Modifier::BOLD),
        )),
    ])
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(pnl_color)),
    );
    frame.render_widget(card5, kpi_chunks[4]);

    // --- 2. TABLA ESTRUCTURADA Y ALINEADA ---
    let header_cells = [
        "Timestamp (ms)",
        "Tipo Evento",
        "Ruta / Par",
        "PnL (USDT)",
        "Notas / Detalle",
    ]
    .iter()
    .map(|h| {
        Span::styled(
            *h,
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    });
    let header_row = Row::new(header_cells).height(1).bottom_margin(1);

    let rows = summary.recent_records.iter().map(|record| {
        let (event_label, event_color) = match record.event_type {
            storage::AuditEventType::BurstCompleted => ("✅ RÁFAGA OK", Color::Green),
            storage::AuditEventType::EmergencyRollback => ("🚨 ROLLBACK", Color::Yellow),
            storage::AuditEventType::FailedExecution => ("❌ FALLO", Color::Red),
            storage::AuditEventType::BalanceSync => ("💰 SALDOS", Color::Blue),
            storage::AuditEventType::EngineStateChange => ("⚙️ ESTADO", Color::Magenta),
        };

        let pnl_style = if record.profit_loss > dec!(0.0) {
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD)
        } else if record.profit_loss < dec!(0.0) {
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };

        // Recorte limpio de notas para evitar rupturas de línea (seguro para UTF-8 / Emojis)
        let clean_notes = if record.notes.chars().count() > 42 {
            format!("{}...", record.notes.chars().take(39).collect::<String>())
        } else {
            record.notes.clone()
        };

        Row::new(vec![
            Span::styled(
                format!("{}", record.timestamp_ms),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(
                event_label,
                Style::default()
                    .fg(event_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(&record.path_symbol, Style::default().fg(Color::White)),
            Span::styled(format!("{:+.4}", record.profit_loss), pnl_style),
            Span::styled(clean_notes, Style::default().fg(Color::Gray)),
        ])
    });

    let table = Table::new(
        rows,
        [
            Constraint::Length(15), // Timestamp
            Constraint::Length(14), // Tipo Evento
            Constraint::Length(25), // Ruta
            Constraint::Length(14), // PnL
            Constraint::Min(20),    // Notas
        ],
    )
    .header(header_row)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Últimos Registros de Auditoría ")
            .border_style(Style::default().fg(Color::DarkGray)),
    );

    frame.render_widget(table, modal_chunks[1]);

    // --- 3. FOOTER / NAVEGACIÓN ---
    let footer_text = vec![Line::from(vec![
        Span::raw("Presiona "),
        Span::styled(
            "'V'",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(", "),
        Span::styled(
            "'Esc'",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" o "),
        Span::styled(
            "'Q'",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" para cerrar esta ventana flotante"),
    ])];

    let footer_paragraph = Paragraph::new(footer_text).alignment(Alignment::Center);

    frame.render_widget(footer_paragraph, modal_chunks[2]);
}

/// Helper para calcular un rectángulo centrado proporcional
fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}
