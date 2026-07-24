use crate::{
    order_side::OrderSide, order_status::OrderStatus, price::Price, quantity::Quantity,
    symbol::Symbol,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Order {
    symbol: Symbol,
    price: Price,
    quantity: Quantity,
    side: OrderSide,
    status: OrderStatus,
}

impl Order {
    pub fn new(symbol: Symbol, price: Price, quantity: Quantity, side: OrderSide) -> Self {
        Self {
            symbol,
            price,
            quantity,
            side,
            status: OrderStatus::Created,
        }
    }

    pub fn symbol(&self) -> &Symbol {
        &self.symbol
    }

    pub fn price(&self) -> &Price {
        &self.price
    }

    pub fn quantity(&self) -> &Quantity {
        &self.quantity
    }

    pub fn side(&self) -> &OrderSide {
        &self.side
    }

    pub fn status(&self) -> &OrderStatus {
        &self.status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_order_starts_in_created_status() {
        let order = Order::new(
            Symbol::new("BTCUSDT").unwrap(),
            Price::new(10.0).unwrap(),
            Quantity::new(1.0).unwrap(),
            OrderSide::Buy,
        );
        assert_eq!(order.status(), &OrderStatus::Created);
    }
}
