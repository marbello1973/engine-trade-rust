use common::error::EngineError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    value: String,
}

impl Symbol {
    pub fn new(value: impl Into<String>) -> Result<Self, EngineError> {
        let value = value.into();
        if value.is_empty() {
            return Err(EngineError::InvalidSymbol);
        }
        Ok(Self { value })
    }

    pub fn value(&self) -> &str {
        &self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_symbol() {
        let symbol = Symbol::new("BTCUSDT").unwrap();
        assert_eq!(symbol.value(), "BTCUSDT");
    }

    #[test]
    fn rejects_empty_symbol() {
        let symbol = Symbol::new("");
        assert_eq!(symbol, Err(EngineError::InvalidSymbol));
    }
}
