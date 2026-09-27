use common::error::EngineError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    value: String,
}

impl Symbol {
    pub fn new(value: impl Into<String>) -> Result<Self, EngineError> {
        let value = value.into();
        Self::validate(&value)?;
        Ok(Self { value })
    }

    fn validate(value: &str) -> Result<(), EngineError> {
        if value.is_empty() {
            return Err(EngineError::InvalidSymbol);
        }
        Ok(())
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn as_str(&self) -> &str {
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
