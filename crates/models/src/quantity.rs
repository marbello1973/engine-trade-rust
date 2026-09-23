use common::error::EngineError;
use rust_decimal::Decimal;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quantity {
    value: Decimal,
}

impl Quantity {
    pub fn new(value: Decimal) -> Result<Self, EngineError> {
        Self::validate(value)?;
        Ok(Self { value })
    }

    fn validate(value: Decimal) -> Result<(), EngineError> {
        if value <= Decimal::ZERO {
            return Err(EngineError::InvalidQuantity);
        }
        
        Ok(())
    }

    pub fn value(&self) -> Decimal {
        self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn creates_valid_quantity() {
        assert!(Quantity::new(dec!(42.0)).is_ok());
    }

    #[test]
    fn rejects_zero_quantity() {
        assert!(Quantity::new(dec!(0.0)).is_err());
    }

    #[test]
    fn rejects_negative_quantity() {
        assert!(Quantity::new(dec!(-1.0)).is_err());
    }

    // #[test]
    // fn rejects_infinite_quantity() {
    //     assert!(Quantity::new(Decimal::INFINITY).is_err());
    //     assert!(Quantity::new(Decimal::NEG_INFINITY).is_err());
    // }

    // #[test]
    // fn rejects_nan_quantity() {
    //     assert!(Quantity::new(Decimal::NAN).is_err());
    // }
}
