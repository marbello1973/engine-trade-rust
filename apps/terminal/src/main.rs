mod app;
mod event;
mod tui;
mod ui;

use app::App;
use common::error::EngineError;
use crossterm::event::KeyCode;
use event::{AppEvent, EventHandler};
use std::time::Duration;

fn main() -> Result<(), EngineError> {
    let mut terminal = tui::init().map_err(|_| EngineError::InvalidSymbol)?;
    let mut app = App::new()?;
    let events = EventHandler::new(Duration::from_millis(1000));
    loop {
        terminal 
        .draw(|frame| ui::render(frame, &app)) 
        .map_err(|_| EngineError::InvalidSymbol)?;

        match events.next().map_err(|_| EngineError::InvalidSymbol)? { 
            AppEvent::Key(key_event) => match key_event.code { 
                KeyCode::Char('q') | KeyCode::Char('Q') => break, 
                KeyCode::Char('p') | KeyCode::Char('P') => { 
                    app.is_running = !app.is_running; 
                } 
                _ => {} 
            }, 
            AppEvent::Tick => { 
                app.tick()?; 
            } 
        }
    }
    tui::restore().map_err(|_| EngineError::InvalidSymbol)?;
    Ok(())
}
