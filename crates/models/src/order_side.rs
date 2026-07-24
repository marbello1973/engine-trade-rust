#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderSide {
    Buy,
    Sell,
}

impl OrderSide {
    pub fn opposite(&self) -> Self {
        match self {
            OrderSide::Buy => OrderSide::Sell,
            OrderSide::Sell => OrderSide::Buy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_buy_side() {
        assert_eq!(OrderSide::Buy, OrderSide::Buy);
    }

    #[test]
    fn creates_sell_side() {
        assert_eq!(OrderSide::Sell, OrderSide::Sell);
    }
}
