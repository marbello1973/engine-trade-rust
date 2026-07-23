#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    Unknown,
    InvalidSymbol,
    InvalidConfiguration,
    InvalidState,
    Network,
    Storage,
}
