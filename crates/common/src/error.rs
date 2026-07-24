#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    Unknown,
    InvalidSymbol,
    InvalidConfiguration,
    InvalidQuantity,
    InvalidPrice,
    InvalidState,
    Network,
    Storage,
}
