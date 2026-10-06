use common::error::EngineError;
use models::{
    order::Order, order_status::OrderStatus, price::Price, quantity::Quantity, symbol::Symbol,
};

/// Representa la punta del libro de órdenes (Mejor Bid y Mejor Ask).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderBookTicker {
    pub symbol: Symbol,
    pub bid_price: Price,
    pub bid_quantity: Quantity,
    pub ask_price: Price,
    pub ask_quantity: Quantity,
}

/// Contrato para obtener datos de mercado en tiempo real.
pub trait MarketDataClient {
    fn get_ticker(&self, symbol: &Symbol) -> Result<OrderBookTicker, EngineError>;
    fn update_ticker(&mut self, ticker: OrderBookTicker) -> Result<(), EngineError>;
}

/// Contrato de ejecucion y gestion de órdenes.
pub trait ExecutionClient {
    fn place_order(&mut self, order: Order) -> Result<Order, EngineError>;
    fn get_order_status(&self, symbol: &Symbol) -> Result<OrderStatus, EngineError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockExchange;
    use models::order_side::OrderSide;
    use rust_decimal_macros::dec;

    fn setup_mock() -> MockExchange {
        let mut mock = MockExchange::new();
        let symbol = Symbol::new("BTCUSDT").unwrap();
        let ticker = OrderBookTicker {
            symbol,
            bid_price: Price::new(dec!(50000.0)).unwrap(),
            bid_quantity: Quantity::new(dec!(1.5)).unwrap(),
            ask_price: Price::new(dec!(50010.0)).unwrap(),
            ask_quantity: Quantity::new(dec!(2.0)).unwrap(),
        };
        mock.set_ticker(ticker);
        // A-7: el simulador exige saldo real para llenar el BUY (costo 5,001).
        mock.seed_balance("USDT", dec!(10000.0));
        mock
    }

    #[test]
    fn retrieves_ticker_correctly() {
        let mock = setup_mock();
        let symbol = Symbol::new("BTCUSDT").unwrap();
        let ticker = mock.get_ticker(&symbol).unwrap();
        assert_eq!(ticker.bid_price.value(), dec!(50000.0));
        assert_eq!(ticker.ask_price.value(), dec!(50010.0));
    }

    #[test]
    fn places_and_fills_order_in_mock() {
        let mut mock = setup_mock();
        let symbol = Symbol::new("BTCUSDT").unwrap();

        let order = Order::new(
            symbol.clone(),
            Price::new(dec!(50010.0)).unwrap(),
            Quantity::new(dec!(0.1)).unwrap(),
            OrderSide::Buy,
        );
        let executed_order = mock.place_order(order).unwrap();
        assert_eq!(executed_order.status(), &OrderStatus::Filled);
        let status = mock.get_order_status(&symbol).unwrap();
        assert_eq!(status, OrderStatus::Filled);
    }
}
