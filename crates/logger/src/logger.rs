use crate::level::LogLevel;
use common::{error::EngineError, traits::Initializable};

pub struct Logger {
    level: LogLevel,
}

impl Initializable for Logger {
    fn initialize(&mut self) -> Result<(), EngineError> {
        println!("Logger inicializado");
        Ok(())
    }
}

impl Logger {
    pub fn new() -> Self {
        Self {
            level: LogLevel::Info,
        }
    }

    pub fn level(&self) -> LogLevel {
        self.level
    }
}
