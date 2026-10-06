use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    Unknown,
    InvalidSymbol,
    InvalidConfiguration,
    InvalidStateTransition,
    InvalidQuantity,
    InvalidPrice,
    /// A-7: el simulador (o el exchange) rechaza la orden por saldo insuficiente.
    InsufficientBalance,
    InvalidState,
    Network,
    Storage,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

impl std::error::Error for EngineError {}
