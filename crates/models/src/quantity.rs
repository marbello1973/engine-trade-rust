use common::error::EngineError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quantity {
    value: f64,
}

impl Quantity {
    pub fn new(value: f64) -> Result<Self, EngineError> {
        Self::validate(value)?;
        Ok(Self { value })
    }

    fn validate(value: f64) -> Result<(), EngineError> {
        if value.is_nan() {
            return Err(EngineError::InvalidQuantity);
        }
        if value.is_infinite() {
            return Err(EngineError::InvalidQuantity);
        }
        if value <= 0.0 {
            return Err(EngineError::InvalidQuantity);
        }
        Ok(())
    }

    pub fn value(&self) -> f64 {
        self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_valid_quantity() {
        assert!(Quantity::new(42.0).is_ok());
    }

    #[test]
    fn rejects_zero_quantity() {
        assert!(Quantity::new(0.0).is_err());
    }

    #[test]
    fn rejects_negative_quantity() {
        assert!(Quantity::new(-1.0).is_err());
    }

    #[test]
    fn rejects_infinite_quantity() {
        assert!(Quantity::new(f64::INFINITY).is_err());
        assert!(Quantity::new(f64::NEG_INFINITY).is_err());
    }

    #[test]
    fn rejects_nan_price() {
        assert!(Quantity::new(f64::NAN).is_err());
    }
}
