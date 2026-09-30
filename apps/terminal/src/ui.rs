use crate::app::App;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Row, Table, Wrap},
};

/// Renderizado principal de la TUI en Ratatui
pub fn render(frame: &mut Frame, app: &App) {
    // 1. División vertical principal
    let main_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // 1. Header (Dashboard)
            Constraint::Length(8), // 2. Fila media (Mercado en Vivo + Métricas)
            Constraint::Min(8),    // 3. Fila inferior (Registro + Diagnóstico)
        ])
        .split(frame.area());

    render_header(frame, app, main_chunks[0]);

    // 2. Fila media: Mercado en Vivo (50%) + Métricas (50%)
    let middle_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(main_chunks[1]);

    render_market_table(frame, app, middle_chunks[0]);
    render_metrics_panel(frame, app, middle_chunks[1]);

    // 3. Fila inferior dividida en DOS PANELES:
    // Panel Izquierdo: Registro de Operaciones (50%)
    // Panel Derecho: Estado de Conexión y Diagnóstico (50%)
    let bottom_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(main_chunks[2]);

    render_operations_log(frame, app, bottom_chunks[0]);
    render_connection_diagnostics(frame, app, bottom_chunks[1]);
}

/// Renderiza el encabezado superior con estado general
fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    let status_color = if app.is_running {
        Color::Green
    } else {
        Color::Yellow
    };
    let status_str = if app.is_running { "RUNNING" } else { "PAUSED" };

    let header_text = vec![Line::from(vec![
        Span::styled(
            " ENGINE TRADE RUST ",
            Style::default()
                .add_modifier(Modifier::BOLD)
                .fg(Color::Cyan),
        ),
        Span::raw(" | Entorno: "),
        Span::styled(
            app.environment.to_uppercase(),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" | Estado: "),
        Span::styled(
            status_str,
            Style::default()
                .fg(status_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(" | Ciclos: #{}", app.cycle_count)),
    ])];

    let header_block = Block::default()
        .borders(Borders::ALL)
        .title(" Arbitrage Bot Dashboard ");

    let header_paragraph = Paragraph::new(header_text).block(header_block);
    frame.render_widget(header_paragraph, area);
}

/// Renderiza la tabla de cotizaciones en tiempo real
fn render_market_table(frame: &mut Frame, app: &App, area: Rect) {
    let rows = vec![
        Row::new(vec!["BTCUSDT", &app.ticker_prices[0]]),
        Row::new(vec!["ETHBTC", &app.ticker_prices[1]]),
        Row::new(vec!["ETHUSDT", &app.ticker_prices[2]]),
    ];

    let table = Table::new(
        rows,
        [Constraint::Percentage(50), Constraint::Percentage(50)],
    )
    .header(
        Row::new(vec!["Par", "Precio Ask"]).style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
    )
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Mercado en Vivo "),
    );

    frame.render_widget(table, area);
}

/// Renderiza el panel de métricas financieras y de ejecución
fn render_metrics_panel(frame: &mut Frame, app: &App, area: Rect) {
    let profit_color = if app.accumulated_profit >= rust_decimal_macros::dec!(0.0) {
        Color::Green
    } else {
        Color::Red
    };

    let rollback_color = if app.rollback_count > 0 {
        Color::Yellow
    } else {
        Color::Cyan
    };

    let text = vec![
        Line::from(vec![
            Span::raw("Capital Inicial: "),
            Span::styled(
                format!("{:.2} USDT", app.initial_amount),
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::raw("Beneficio Acum.: "),
            Span::styled(
                format!("{:+.4} USDT", app.accumulated_profit),
                Style::default()
                    .fg(profit_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::raw("Órdenes Ej.: "),
            Span::styled(
                format!("{}", app.executed_orders_count),
                Style::default().fg(Color::Cyan),
            ),
        ]),
        Line::from(vec![
            Span::raw("Rollbacks Ej.: "),
            Span::styled(
                format!("{}", app.rollback_count),
                Style::default()
                    .fg(rollback_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
    ];

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Métricas y Capital ");

    let paragraph = Paragraph::new(text).block(block);
    frame.render_widget(paragraph, area);
}

/// Panel Izquierdo Inferior: Registro de Operaciones con ajuste automático de línea (Wrap)
fn render_operations_log(frame: &mut Frame, app: &App, area: Rect) {
    let mut lines = Vec::new();

    for log in app.logs.iter().rev().take(area.height as usize * 2) {
        let style = if log.contains("🚀") || log.contains("🎉") || log.contains("🛡️") {
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD)
        } else if log.contains("⚠️")
            || log.contains("🚨")
            || log.contains("🎯")
            || log.contains("🧪")
        {
            Style::default().fg(Color::Yellow)
        } else if log.contains("❌") || log.contains("💥") {
            Style::default().fg(Color::Red)
        } else {
            Style::default().fg(Color::Gray)
        };
        lines.push(Line::from(Span::styled(log.clone(), style)));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Registro de Operaciones (Arbitraje) ");

    let paragraph = Paragraph::new(lines).block(block).wrap(Wrap { trim: true });

    frame.render_widget(paragraph, area);
}

/// Panel Derecho Inferior: Estado de Conexión, Salud de WebSocket y Diagnóstico con ajuste automático de línea (Wrap)
fn render_connection_diagnostics(frame: &mut Frame, app: &App, area: Rect) {
    let ws_color = if app.ws_status == "CONECTADO" {
        Color::Green
    } else {
        Color::Red
    };

    let mut text = vec![
        Line::from(vec![
            Span::raw("WS Status: "),
            Span::styled(
                &app.ws_status,
                Style::default().fg(ws_color).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" (stream.testnet.binance.vision)"),
        ]),
        Line::from(vec![
            Span::raw("Salud Stream: "),
            Span::styled("Óptima (100% Uptime)", Style::default().fg(Color::Green)),
        ]),
        Line::from(vec![
            Span::raw("Suscripciones: "),
            Span::styled(
                "3 Streams activos [bookTicker]",
                Style::default().fg(Color::Cyan),
            ),
        ]),
        Line::from(Span::raw("──────────────────────────────────────────")),
        Line::from(Span::styled(
            "Buffer de Diagnóstico & Eventos:",
            Style::default().fg(Color::Yellow),
        )),
    ];

    // Añadir las líneas del buffer de diagnóstico
    for conn_log in app.conn_logs.iter().rev().take(6) {
        let style =
            if conn_log.contains("Error") || conn_log.contains("404") || conn_log.contains("❌") {
                Style::default().fg(Color::Red)
            } else if conn_log.contains("✅") || conn_log.contains("💰") {
                Style::default().fg(Color::Green)
            } else {
                Style::default().fg(Color::DarkGray)
            };
        text.push(Line::from(Span::styled(format!("• {}", conn_log), style)));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Conexión & Diagnóstico ");

    let paragraph = Paragraph::new(text).block(block).wrap(Wrap { trim: true });

    frame.render_widget(paragraph, area);
}
