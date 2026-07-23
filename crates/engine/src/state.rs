//! Estados del Trading Engine.
/// Representa el estado actual del motor.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineState {
    /// El motor fue creado pero aún no inicia.
    Created,

    /// Inicializando componentes.
    Initializing,

    /// Todo listo para operar.
    Ready,

    /// Ejecutando el ciclo principal.
    Running,

    /// Pausado por el usuario.
    Paused,

    /// Cerrando recursos.
    Stopping,

    /// Detenido correctamente.
    Stopped,

    /// Error crítico.
    Failed,
}
