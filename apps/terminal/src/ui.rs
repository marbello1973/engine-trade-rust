use ratatui::{ 
    layout::{Constraint, Direction, Layout, Rect}, 
    style::{Color, Modifier, Style}, 
    text::{Line, Span}, 
    widgets::{Block, Borders, Cell, Paragraph, Row, Table, Wrap}, 
    Frame, 
};
use crate::app::App;

pub fn render(frame: &mut Frame, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Header
            Constraint::Length(8), // Precios y Métricas (2 columnas)
            Constraint::Min(8), // Tabla de Órdenes y Logs
            Constraint::Length(3), // Footer con atajos de teclado
        ]).split(frame.area());

        render_header(frame, app, chunks[0]);
        render_middle_section(frame, app, chunks[1]);
        render_bottom_section(frame, app, chunks[2]);
        render_footer(frame, chunks[3]);
}

fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    let status_style = if app.is_running {
        Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)
    }else {
        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
    };

    let status_str = if app.is_running { "RUNNING" } else { "PAUSED" };

    let header_text = vec![Line::from(vec![ 
        Span::styled(" ENGINE TRADE RUST ", 
        Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)), 
        Span::raw(" | Estado: "), Span::styled(status_str, status_style), 
        Span::raw(format!(" | Ciclos: #{}", app.cycle_count)), 
    ])];

    let header = Paragraph::new(header_text) 
        .block(Block::default()
        .borders(Borders::ALL)
        .title(" Arbitrage Bot Dashboard ")); 
    frame.render_widget(header, area);
}

fn render_middle_section(frame: &mut Frame, app: &App, area: Rect) { 
    let chunks = Layout::default() 
        .direction(Direction::Horizontal) 
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)]) 
        .split(area);

    // Panel Izquierdo: Tickers de Mercado 
    let ticker_rows = vec![ 
        Row::new(vec!["BTCUSDT", &app.ticker_prices[0]]), 
        Row::new(vec!["ETHBTC", &app.ticker_prices[1]]), 
        Row::new(vec!["ETHUSDT", &app.ticker_prices[2]]), 
    ];

    let ticker_table = Table::new( 
        ticker_rows, 
        [Constraint::Percentage(50), Constraint::Percentage(50)], ) 
        .header(Row::new(vec!["Par", "Precio Ask"]).style(Style::default().fg(Color::Yellow))) 
        .block(Block::default().borders(Borders::ALL).title(" Mercado en Vivo ")
    );

    frame.render_widget(ticker_table, chunks[0]);

    // Panel Derecho: Métricas Financieras 
    let metrics_text = vec![ 
        Line::from(format!("Capital Inicial: {} USDT", app.initial_amount)), 
        Line::from(format!("Beneficio Acum.: +{} USDT", app.accumulated_profit)), 
        Line::from(format!("Órdenes Ej.: {}", app.executed_orders_count)), 
    ];

    let metrics_panel = Paragraph::new(metrics_text) 
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Métricas y Capital ")
        );
    frame.render_widget(metrics_panel, chunks[1]);
}

fn render_bottom_section(frame: &mut Frame, app: &App, area: Rect) { 
    let rows: Vec<Row> = app
        .logs
        .iter()
        .rev()
        .take(10)
        .map(|log| Row::new(vec![Cell::from(log.as_str())]))
        .collect();

    let logs_table = Table::new(rows, [Constraint::Percentage(100)])
        .block(Block::default().borders(Borders::ALL).title(" Registro de Operaciones y Actividad "));

    frame.render_widget(logs_table, area);
}

fn render_footer(frame: &mut Frame, area: Rect) { 
    let footer_text = Paragraph::new("[Q] Salir | [P] Pausar/Reanudar") 
        .style(Style::default().fg(Color::DarkGray)) 
        .block(Block::default().borders(Borders::ALL)); 
    frame.render_widget(footer_text, area); 
}
