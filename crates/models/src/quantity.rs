use common::error::EngineError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quantity {
    value: f64,
}

impl Quantity {
    pub fn new(value: f64) -> Result<Self, EngineError>{
        Self::validate(value)?;
        Ok(Self { value })
    }

    fn validate(value: f64) -> Result<(), EngineError> {
         if value.is_nan() {
            return Err(EngineError::InvalidPrice);
        }
        if value.is_infinite() {
            return Err(EngineError::InvalidPrice);
        }
        if value <= 0.0 {
            return Err(EngineError::InvalidPrice);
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
    fn creates_valid_quantity(){
        assert!(Quantity::new(42.0).is_ok());
    }
    
}

