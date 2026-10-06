#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderSide {
    Buy,
    Sell,
}

impl OrderSide {
    /// Devuelve la representación requerida por la API de Binance ("BUY" / "SELL")
    pub fn as_str(&self) -> &'static str {
        match self {
            OrderSide::Buy => "BUY",
            OrderSide::Sell => "SELL",
        }
    }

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

    #[test]
    fn buy_opposite_is_sell() {
        assert_eq!(OrderSide::Buy.opposite(), OrderSide::Sell);
    }

    #[test]
    fn sell_opposite_is_buy() {
        assert_eq!(OrderSide::Sell.opposite(), OrderSide::Buy);
    }
}
