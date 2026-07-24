#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    Unknown,
    InvalidSymbol,
    InvalidConfiguration,
    InvalidQauntity,
    InvalidPrice,
    InvalidState,
    Network,
    Storage,
}
