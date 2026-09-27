use std::collections::HashMap;
use common::error::EngineError;
use models::{order::Order, order_status::OrderStatus, price::Price, quantity::Quantity, symbol::Symbol};
//use rust_decimal::Decimal;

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
}

/// Contrato de ejecucion y gestion de órdenes.
pub trait ExecutionClient {
    fn place_order(&mut self, order: Order) -> Result<Order, EngineError>;
    fn cancel_order(&mut self, symbol: &Symbol) -> Result<(), EngineError>;
    fn get_order_status(&self, symbol: &Symbol) -> Result<OrderStatus, EngineError>;
}

/// Cliente simulado en memoria para entorno controlado (Testnet / Mocks).
#[derive(Debug, Default)]
pub struct MockExchange {
    tickers: HashMap<String, OrderBookTicker>,
    orders: HashMap<String, Order>,
}

impl MockExchange {
    pub fn new() -> Self {
        Self {
            tickers: HashMap::new(),
            orders: HashMap::new(),
        }
    }

    /// Permitir mostrar precios fictisos para pruebas.
    pub fn set_ticker(&mut self, ticker: OrderBookTicker) {
        self.tickers.insert(ticker.symbol.as_str().to_string(), ticker);
    }
}

impl MarketDataClient for MockExchange { 
    fn get_ticker(&self, symbol: &Symbol) -> Result<OrderBookTicker, EngineError> {
        self.tickers
        .get(symbol.as_str())
        .cloned()
        .ok_or(EngineError::InvalidSymbol)
    }
}

impl ExecutionClient for MockExchange {
    fn place_order(&mut self, mut order: Order) -> Result<Order, EngineError> {
        order.submit()?;
        order.fill()?;

        self.orders.insert(order.symbol().as_str().to_string(), order.clone());
        Ok(order)
    }

    fn cancel_order(&mut self, symbol: &Symbol) -> Result<(), EngineError> {
        if let Some(order) = self.orders.get_mut(symbol.as_str()) {
            order.cancel()?;
            Ok(())
        } else {
            Err(EngineError::InvalidSymbol)
        }
    }

    fn get_order_status(&self, symbol: &Symbol) -> Result<OrderStatus, EngineError> {
        self.orders
        .get(symbol.as_str())
        .map(|order| order.status().clone())
        .ok_or(EngineError::InvalidSymbol)
    }
}


#[cfg(test)] 
mod tests { 
    use super::*; 
    use models::order_side::OrderSide; 
    use rust_decimal_macros::dec; 

    fn setup_mock() -> MockExchange { 
        let mut mock = MockExchange::new(); 
        let symbol = Symbol::new("BTCUSDT").unwrap(); 
        let ticker = OrderBookTicker { 
            symbol, bid_price: Price::new(dec!(50000.0)).unwrap(), 
            bid_quantity: Quantity::new(dec!(1.5)).unwrap(), ask_price: Price::new(dec!(50010.0)).unwrap(), 
            ask_quantity: Quantity::new(dec!(2.0)).unwrap(), 
        }; 
        mock.set_ticker(ticker); 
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
        let order = Order::new( symbol.clone(), Price::new(dec!(50010.0)).unwrap(), Quantity::new(dec!(0.1)).unwrap(), OrderSide::Buy, ); 
        let executed_order = mock.place_order(order).unwrap(); 
        assert_eq!(executed_order.status(), &OrderStatus::Filled); 
        let status = mock.get_order_status(&symbol).unwrap(); 
        assert_eq!(status, OrderStatus::Filled); 
    } 
}
