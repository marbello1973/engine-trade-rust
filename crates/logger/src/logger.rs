use common::{error::EngineError, traits::Initializable};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

// #[derive(Debug, Clone, Copy, PartialEq, Eq)]
// pub enum LogLevel {
//     Info,
//     Warn,
//     Error,
// }

pub struct Logger {
    initialized: bool,
    _guard: Option<WorkerGuard>,
}

impl Default for Logger {
    fn default() -> Self {
        Self::new()
    }
}

impl Logger {
    pub fn new() -> Self {
        Self { 
            initialized: false,
            _guard: None,
        }
    }
}

impl Initializable for Logger {
    fn initialize(&mut self) -> Result<(), EngineError> {
        if self.initialized {
            return Ok(());
        }
        // Crear directorio de logs si no existe
        std::fs::create_dir_all("logs").map_err(|_| EngineError::InvalidStateTransition)?;

        // Configurar appender no bloqueante a archivo
        let file_appender = tracing_appender::rolling::daily("logs", "engine_log");
        let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

        let filter = EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new("info"));

        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(
                fmt::layer()
                    .with_writer(non_blocking)
                    .with_ansi(false)
                    .with_target(true)

            ).try_init();

            self._guard = Some(guard);
            self.initialized = true;

            tracing::info!("Sistema de logging (tracing) inicalizado correctamente");
        Ok(())
    }
}