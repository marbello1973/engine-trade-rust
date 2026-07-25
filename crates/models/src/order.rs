use common::error::EngineError;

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

    pub fn submit(&mut self) -> Result<(), EngineError> {
        match self.status {
            OrderStatus::Created => {
                self.status = OrderStatus::Submitted;
                Ok(())
            }
            _ => Err(EngineError::InvalidStateTransition),
        }
    }

    pub fn cancel(&mut self) -> Result<(), EngineError> {
        match self.status {
            OrderStatus::Created | OrderStatus::Submitted => {
                self.status = OrderStatus::Cancelled;
                Ok(())
            }
            _ => Err(EngineError::InvalidStateTransition),
        }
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

    #[test]
    fn created_order_can_be_submitted() {
        let mut order = Order::new(
            Symbol::new("BTCUSDT").unwrap(),
            Price::new(10.0).unwrap(),
            Quantity::new(1.0).unwrap(),
            OrderSide::Buy,
        );
        assert!(order.submit().is_ok());
        assert_eq!(order.status(), &OrderStatus::Submitted);
    }

    #[test]
    fn created_order_can_be_cancelled() {
        let mut order = Order::new(
            Symbol::new("BTCUSDT").unwrap(),
            Price::new(10.0).unwrap(),
            Quantity::new(1.0).unwrap(),
            OrderSide::Buy,
        );
        assert!(order.cancel().is_ok());
        assert_eq!(order.status(), &OrderStatus::Cancelled);
    }

    #[test]
    fn submitted_order_can_be_cancelled() {
        let mut order = Order::new(
            Symbol::new("BTCUSDT").unwrap(),
            Price::new(10.0).unwrap(),
            Quantity::new(1.0).unwrap(),
            OrderSide::Buy,
        );
        assert!(order.submit().is_ok());
        assert!(order.cancel().is_ok());
        assert_eq!(order.status(), &OrderStatus::Cancelled);
    }

    #[test]
    fn filled_order_cannot_be_submitted() {
        todo!()
    }
}

/*
pub fn submit(&mut self) -> Result<(), EngineError> {
    if self.status != OrderStatus::Created {
        return Err(EngineError::InvalidStateTransition);
    }
    self.status = OrderStatus::Submitted;
    Ok(())
}

pub fn cancel(&mut self) -> Result<(), EngineError> {
    if self.status != OrderStatus::Submitted {
        return Err(EngineError::InvalidStateTransition);
    }
    self.status = OrderStatus::Cancelled;
    Ok(())
}

pub fn fill(&mut self) -> Result<(), EngineError> {
    if self.status != OrderStatus::Submitted {
        return Err(EngineError::InvalidStateTransition);
    }
    self.status = OrderStatus::Filled;
    Ok(())
}

pub fn reject(&mut self) -> Result<(), EngineError> {
    if self.status != OrderStatus::Submitted {
        return Err(EngineError::InvalidStateTransition);
    }
    self.status = OrderStatus::Rejected;
    Ok(())
}


Metodos adicionales
pub fn cancel(&mut self) -> Result<(), EngineError> {
    todo!()
}

pub fn fill(&mut self) -> Result<(), EngineError> {
    todo!()
}

pub fn reject(&mut self) -> Result<(), EngineError> {
    todo!()
}

Test
#[test]
fn created_order_can_be_submitted() {
    let mut order = Order::new(
        Symbol::new("BTCUSDT").unwrap(),
        Price::new(10.0).unwrap(),
        Quantity::new(1.0).unwrap(),
        OrderSide::Buy,
    );
    order.submit();
    assert_eq!(order.status(), &OrderStatus::Submitted);
}

#[test]
fn filled_order_cannot_be_submitted() {
    let mut order = Order::new(
        Symbol::new("BTCUSDT").unwrap(),
        Price::new(10.0).unwrap(),
        Quantity::new(1.0).unwrap(),
        OrderSide::Buy,
    );
    order.submit();
    order.fill();
    assert_eq!(order.status(), &OrderStatus::Filled);
    order.submit();
    assert_eq!(order.status(), &OrderStatus::Filled);
}

#[test]
fn cancelled_order_cannot_be_filled() {
    let mut order = Order::new(
        Symbol::new("BTCUSDT").unwrap(),
        Price::new(10.0).unwrap(),
        Quantity::new(1.0).unwrap(),
        OrderSide::Buy,
    );
    order.submit();
    order.cancel();
    order.fill();
    assert_eq!(order.status(), &OrderStatus::Cancelled);
}

*/
