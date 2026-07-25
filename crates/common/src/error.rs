#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    Unknown,
    InvalidSymbol,
    InvalidConfiguration,
    InvalidStateTransition,
    InvalidQuantity,
    InvalidPrice,
    InvalidState,
    Network,
    Storage,
}
