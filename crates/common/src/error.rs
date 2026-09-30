use std::fmt;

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


impl fmt::Display for EngineError { 
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { 
        write!(f, "{:?}", self) 
    } 
}

impl std::error::Error for EngineError {}