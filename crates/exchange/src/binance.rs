pub mod client;
pub mod dto;
pub mod ws_client;

use common::error::EngineError;
use futures_util::StreamExt;
use hmac::KeyInit;
use models::{
    OrderStatus, order::Order, order_side::OrderSide, price::Price, quantity::Quantity,
    symbol::Symbol,
};
use reqwest::header::{HeaderMap, HeaderValue};
use rust_decimal::Decimal;
use serde::Deserialize;
use std::{
    collections::HashMap,
    str::FromStr,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message};

use crate::{ExecutionClient, MarketDataClient, OrderBookTicker};

const TESNET_BASE_URL: &str = "https://testnet.binance.vision";

/// DTO para deserializar la respuesta de Binance /api/v3/ticker/bookTicker
#[derive(Debug, Deserialize)]
struct BinanceBookTickerResponse {
    #[serde(rename = "bidPrice")]
    bid_price: String,
    #[serde(rename = "bidQty")]
    bid_qty: String,
    #[serde(rename = "askPrice")]
    ask_price: String,
    #[serde(rename = "askQty")]
    ask_qty: String,
}

/// DTO para deserializar el evento WebSocket de Binance:
#[derive(Debug, Deserialize)]
struct BinanceWsBookTicker {
    #[serde(rename = "s")]
    symbol: String,
    #[serde(rename = "b")]
    bid_price: String,
    #[serde(rename = "B")]
    bid_qty: String,
    #[serde(rename = "a")]
    ask_price: String,
    #[serde(rename = "A")]
    ask_qty: String,
}

#[derive(Debug, Deserialize)]
struct BinanceOrderResponse {
    _symbol: String,
    #[serde(rename = "orderId")]
    _order_id: u64,
    status: String,
    #[serde(rename = "executedQty")]
    _executed_qty: String,
}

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

    /// Genera la firma HMAC-SHA256 requerida por Binance para endpoints privados.
    fn sign_query(&self, query_string: &str) -> String {
        use hmac::{Hmac, Mac};
        use sha2::Sha256;

        type HmacSha256 = Hmac<Sha256>;
        let mut mac = HmacSha256::new_from_slice(self.secret_key.as_bytes())
            .expect("HMAC acepta claves de cualquier longitud");
        mac.update(query_string.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    /// Obtiene en tiempo real la mejor oferta (bid/ask) para un símbolo desde Binance REST API.
    pub async fn fetch_ticker(&mut self, symbol: &Symbol) -> Result<OrderBookTicker, EngineError> {
        let url = format!(
            "{}/api/v3/ticker/bookTicker?symbol={}",
            TESNET_BASE_URL,
            symbol.as_str()
        );
        let response = self
            .http_client
            .get(url)
            .send()
            .await
            .map_err(|_| EngineError::InvalidStateTransition)?
            .json::<BinanceBookTickerResponse>()
            .await
            .map_err(|_| EngineError::InvalidStateTransition)?;

        let bid_price =
            Decimal::from_str(&response.bid_price).map_err(|_| EngineError::InvalidSymbol)?;
        let bid_quantity =
            Decimal::from_str(&response.bid_qty).map_err(|_| EngineError::InvalidSymbol)?;
        let ask_price =
            Decimal::from_str(&response.ask_price).map_err(|_| EngineError::InvalidSymbol)?;
        let ask_quantity =
            Decimal::from_str(&response.ask_qty).map_err(|_| EngineError::InvalidSymbol)?;

        let ticker = OrderBookTicker {
            symbol: symbol.clone(),
            bid_price: Price::new(bid_price)?,
            bid_quantity: Quantity::new(bid_quantity)?,
            ask_price: Price::new(ask_price)?,
            ask_quantity: Quantity::new(ask_quantity)?,
        };

        self.tickers_cache
            .insert(symbol.as_str().to_string(), ticker.clone());
        Ok(ticker)
    }

    /// Envía una orden firmada POST /api/v3/order a Binance Testnet de forma asíncrona.
    pub async fn place_order_signed(&mut self, mut order: Order) -> Result<Order, EngineError> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| EngineError::InvalidStateTransition)?
            .as_millis();

        let side_str = match order.side() {
            OrderSide::Buy => "BUY",
            OrderSide::Sell => "SELL",
        };

        let raw_query = format!(
            "symbol={}&side={}&type=LIMIT&timeInForce=GTC&quantity={}&price={}&timestamp={}",
            order.symbol().as_str(),
            side_str,
            order.quantity().value(),
            order.price().value(),
            timestamp
        );

        let signature = self.sign_query(&raw_query);
        let url = format!(
            "{}/api/v3/order?{}&signature={}",
            TESNET_BASE_URL, raw_query, signature
        );

        let mut headers = HeaderMap::new();
        headers.insert(
            "X-MBX-APIKEY",
            HeaderValue::from_str(&self.api_key)
                .map_err(|_| EngineError::InvalidStateTransition)?,
        );

        order.submit()?;

        let response = self
            .http_client
            .post(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|_| EngineError::InvalidStateTransition)?;

        if response.status().is_success() {
            let res_body = response
                .json::<BinanceOrderResponse>()
                .await
                .map_err(|_| EngineError::InvalidStateTransition)?;
            match res_body.status.as_str() {
                "FILLED" => order.fill()?,
                "NEW" => {}
                _ => {
                    order.cancel()?;
                    return Err(EngineError::InvalidStateTransition);
                }
            }
            Ok(order)
        } else {
            order.cancel()?;
            Err(EngineError::InvalidStateTransition)
        }
    }

    /// Conecta al stream WebSocket de Binance Testnet y escucha eventos @bookTicker en tiempo real.
    pub async fn connect_ws_book_ticker(&mut self, symbol: Symbol) -> Result<(), EngineError> {
        let ws_url = format!(
            "wss://testnet.binance.vision/ws/{}@bookTicker",
            symbol.as_str().to_lowercase()
        );
        let (ws_stream, _) = connect_async(&ws_url)
            .await
            .map_err(|_| EngineError::InvalidStateTransition)?;
        let (_, mut read) = ws_stream.split();

        while let Some(msg) = read.next().await {
            if let Ok(Message::Text(text)) = msg {
                if let Ok(event) = serde_json::from_str::<BinanceWsBookTicker>(&text) {
                    if let (Ok(bp), Ok(bq), Ok(ap), Ok(aq)) = (
                        Decimal::from_str(&event.bid_price),
                        Decimal::from_str(&event.bid_qty),
                        Decimal::from_str(&event.ask_price),
                        Decimal::from_str(&event.ask_qty),
                    ) {
                        if let (Ok(bid_price), Ok(bid_quantity), Ok(ask_price), Ok(ask_quantity)) = (
                            Price::new(bp),
                            Quantity::new(bq),
                            Price::new(ap),
                            Quantity::new(aq),
                        ) {
                            let ticker = OrderBookTicker {
                                symbol: symbol.clone(),
                                bid_price,
                                bid_quantity,
                                ask_price,
                                ask_quantity,
                            };
                            self.tickers_cache.insert(event.symbol, ticker);
                        }
                    }
                }
            }
        }
        Ok(())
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
    fn cancel_order(&mut self, _symbol: &Symbol) -> Result<(), EngineError> {
        Ok(())
    }

    fn get_order_status(&self, _symbol: &Symbol) -> Result<models::OrderStatus, EngineError> {
        Ok(OrderStatus::Filled)
    }
}
