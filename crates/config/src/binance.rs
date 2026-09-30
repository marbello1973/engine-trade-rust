use serde::Deserialize;

/// Credenciales y endpoints de la API de Binance.
#[derive(Debug, Clone, Deserialize)]
pub struct BinanceConfig {
    pub api_key: String,
    pub secret_key: String,
    pub rest_url: String,
    pub ws_url: String,
}

impl Default for BinanceConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            secret_key: String::new(),
            rest_url: "https://testnet.binance.vision".to_string(),
            ws_url: "wss://stream.testnet.binance.vision".to_string(),
        }
    }
}
