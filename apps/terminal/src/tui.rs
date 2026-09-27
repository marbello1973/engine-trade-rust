use std::io::{self, stdout, Stdout};
use crossterm::{ 
    execute, 
    terminal::{
        disable_raw_mode, enable_raw_mode, 
        EnterAlternateScreen, 
        LeaveAlternateScreen
    }, 
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

pub type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

pub fn init() -> io::Result<TuiTerminal> {
    execute!(stdout(), EnterAlternateScreen)?;
    enable_raw_mode()?;

    let backend = CrosstermBackend::new(stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.hide_cursor()?;
    terminal.clear()?;

    // Hook para restaurar la terminal en caso de pánico (panic)
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let _ = restore();
        original_hook(panic_info);
    }));
        Ok(terminal)
}

pub fn restore() -> io::Result<()> { 
    disable_raw_mode()?; 
    execute!(stdout(), 
    LeaveAlternateScreen)?; 
    Ok(()) 
}