use rust_decimal::Decimal;
use serde::Deserialize;

/// Mapea la estructura del evento individual 'bookTicker' transmitido por Binance
#[derive(Debug, Deserialize, Clone)]
pub struct BinanceBookTickerPayload {
    #[serde(rename = "u")]
    pub update_id: u64,
    #[serde(rename = "s")]
    pub symbol: String,
    #[serde(rename = "b")]
    pub bid_price: Decimal,
    #[serde(rename = "B")]
    pub bid_qty: Decimal,
    #[serde(rename = "a")]
    pub ask_price: Decimal,
    #[serde(rename = "A")]
    pub ask_qty: Decimal,
}

/// Envoltorio para los streams combinados de Binance (/stream?streams=...)
#[derive(Debug, Deserialize, Clone)]
pub struct BinanceStreamWrapper {
    pub stream: String,
    pub data: BinanceBookTickerPayload,
}


