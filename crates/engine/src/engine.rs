//! Motor principal del sistema
use crate::EngineBuilder;
use crate::EngineState;
use common::{error::EngineError, traits::Initializable};
use config::Config;
use logger::Logger;
use storage::Storage;

pub struct Engine {
    state: EngineState,
    config: Config,
    logger: Logger,
    storage: Storage,
}

impl Engine {
    /// Crea una nueva instancia del motor
    pub fn new(config: Config, logger: Logger, storage: Storage) -> Self {
        Self {
            state: EngineState::Created,
            config,
            logger,
            storage,
        }
    }

    pub fn run(&mut self) -> Result<(), EngineError> {
        match self.state {
            EngineState::Ready => {
                self.state = EngineState::Running;
                println!("Trading Engine iniciado.");
            }
            _ => {
                println!(
                    "No es posible iniciar motor desde el estado {:?}...",
                    self.state
                );
            }
        }
        Ok(())
    }

    pub fn initialize(&mut self) -> Result<(), EngineError> {
        self.state = EngineState::Initializing;
        self.logger.initialize()?;
        self.storage.initialize()?;
        self.config.initialize()?;
        self.state = EngineState::Ready;
        Ok(())
    }

    pub fn state(&self) -> EngineState {
        self.state
    }

    pub fn builder() -> EngineBuilder {
        EngineBuilder::new()
    }
}

/// Tests
#[cfg(test)]
mod tests {
    use super::*;
    use common::error::EngineError;

    #[test]
    fn engine_starts_in_created_state() {
        let engine = Engine::new(
            config::Config::new(),
            logger::Logger::new(),
            storage::Storage::new(),
        );
        assert_eq!(engine.state(), EngineState::Created);
    }

    #[test]
    fn engine_changes_to_running() -> Result<(), EngineError> {
        let mut engine = Engine::new(
            config::Config::new(),
            logger::Logger::new(),
            storage::Storage::new(),
        );
        engine.initialize()?;
        engine.run()?;
        assert_eq!(engine.state(), EngineState::Running);
        Ok(())
    }
}
