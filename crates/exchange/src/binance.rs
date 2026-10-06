pub mod client;
pub mod dto;
pub mod ws_client;

use common::error::EngineError;
use models::{OrderStatus, order::Order, symbol::Symbol};
use std::collections::HashMap;

use crate::{ExecutionClient, MarketDataClient, OrderBookTicker};

/// Cliente de mercado del `Engine` para entorno testnet: cachea los tickers que
/// la TUI recibe por WebSocket y simula el llenado de órdenes.
///
/// La ejecución firmada real (HMAC-SHA256) vive en `BinanceRestClient`
/// (`binance::client`), que es el único que habla con la API de órdenes.
#[allow(dead_code)]
pub struct BinanceClient {
    api_key: String,
    secret_key: String,
    http_client: reqwest::Client,
    tickers_cache: HashMap<String, OrderBookTicker>,
}

impl BinanceClient {
    pub fn new(api_key: String, secret_key: String) -> Self {
        Self {
            api_key,
            secret_key,
            http_client: reqwest::Client::new(),
            tickers_cache: HashMap::new(),
        }
    }
}

impl MarketDataClient for BinanceClient {
    fn get_ticker(&self, symbol: &Symbol) -> Result<OrderBookTicker, EngineError> {
        self.tickers_cache
            .get(symbol.as_str())
            .cloned()
            .ok_or(EngineError::InvalidSymbol)
    }
    fn update_ticker(&mut self, ticker: OrderBookTicker) -> Result<(), EngineError> {
        self.tickers_cache
            .insert(ticker.symbol.as_str().to_string(), ticker);
        Ok(())
    }
}

impl ExecutionClient for BinanceClient {
    fn place_order(&mut self, order: Order) -> Result<Order, EngineError> {
        let mut executed = order;
        let _ = executed.fill();
        Ok(executed)
    }

    fn get_order_status(&self, _symbol: &Symbol) -> Result<models::OrderStatus, EngineError> {
        Ok(OrderStatus::Filled)
    }
}
