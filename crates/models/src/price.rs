use common::error::EngineError;
use rust_decimal::Decimal;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    value: Decimal,
}

impl Price {
    pub fn new(value: Decimal) -> Result<Self, EngineError> {
        Self::validate(value)?;
        Ok(Self { value })
    }

    fn validate(value: Decimal) -> Result<(), EngineError> {
        if value <= Decimal::ZERO {
            return Err(EngineError::InvalidPrice);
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
    fn creates_valid_price() {
        assert!(Price::new(dec!(10.5)).is_ok());
    }

    #[test]
    fn rejects_zero_price() {
        assert!(Price::new(dec!(0.0)).is_err());
    }

    #[test]
    fn rejects_negative_price() {
        assert!(Price::new(dec!(-1.0)).is_err());
    }

    // #[test]
    // fn rejects_infinite_price() {
    //     assert!(Price::new(Decimal::INFINITY).is_err());
    //     assert!(Price::new(Decimal::NEG_INFINITY).is_err());
    // }

    // #[test]
    // fn rejects_nan_price() {
    //     assert!(Price::new(Decimal::NAN).is_err());
    // }
}
