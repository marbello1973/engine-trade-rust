use hmac::{Hmac, KeyInit, Mac};
use reqwest::Client as HttpClient;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::error::Error;
use std::time::{SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

/// Cliente REST para interactuar con la API de Binance (Spot Testnet o Producción)
#[derive(Debug, Clone)]
pub struct BinanceRestClient {
    api_key: String,
    secret_key: String,
    base_url: String,
    http_client: HttpClient,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Balance {
    pub asset: String,
    pub free: String,
    pub locked: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AccountInformation {
    #[serde(rename = "makerCommission")]
    pub maker_commission: u32,
    #[serde(rename = "takerCommission")]
    pub taker_commission: u32,
    #[serde(rename = "canTrade")]
    pub can_trade: bool,
    pub balances: Vec<Balance>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct OrderResponse {
    pub symbol: String,
    #[serde(rename = "orderId")]
    pub order_id: u64,
    #[serde(rename = "clientOrderId")]
    pub client_order_id: String,
    #[serde(rename = "transactTime")]
    pub transact_time: u64,
    pub price: String,
    #[serde(rename = "origQty")]
    pub orig_qty: String,
    #[serde(rename = "executedQty")]
    pub executed_qty: String,
    pub status: String,
    #[serde(rename = "timeInForce")]
    pub time_in_force: Option<String>,
    #[serde(rename = "type")]
    pub order_type: String,
    pub side: String,
}

/// Representa los filtros operativos de un par en Binance (LOT_SIZE, PRICE_FILTER, MIN_NOTIONAL)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolFilter {
    pub symbol: String,
    pub min_qty: Decimal,
    pub max_qty: Decimal,
    pub step_size: Decimal,
    pub tick_size: Decimal,
    pub min_notional: Decimal,
}

impl SymbolFilter {
    /// Proporciona valores por defecto seguros para pares principales si la API no está disponible
    pub fn default_for(symbol: &str) -> Self {
        match symbol.to_uppercase().as_str() {
            "BTCUSDT" => Self {
                symbol: "BTCUSDT".to_string(),
                min_qty: dec!(0.00001),
                max_qty: dec!(9000.0),
                step_size: dec!(0.00001),
                tick_size: dec!(0.01),
                min_notional: dec!(5.0),
            },
            "ETHBTC" => Self {
                symbol: "ETHBTC".to_string(),
                min_qty: dec!(0.0001),
                max_qty: dec!(9000.0),
                step_size: dec!(0.0001),
                tick_size: dec!(0.00001),
                min_notional: dec!(0.0001),
            },
            "ETHUSDT" => Self {
                symbol: "ETHUSDT".to_string(),
                min_qty: dec!(0.0001),
                max_qty: dec!(9000.0),
                step_size: dec!(0.0001),
                tick_size: dec!(0.01),
                min_notional: dec!(5.0),
            },
            _ => Self {
                symbol: symbol.to_string(),
                min_qty: dec!(0.0001),
                max_qty: dec!(100000.0),
                step_size: dec!(0.0001),
                tick_size: dec!(0.0001),
                min_notional: dec!(5.0),
            },
        }
    }

    /// Trunca/normaliza una cantidad a múltiplos exactos de stepSize hacia abajo (floor)
    pub fn normalize_quantity(&self, raw_qty: Decimal) -> Decimal {
        if self.step_size.is_zero() {
            return raw_qty;
        }
        let steps = (raw_qty / self.step_size).floor();
        steps * self.step_size
    }

    /// Trunca/normaliza un precio a múltiplos exactos de tickSize
    pub fn normalize_price(&self, raw_price: Decimal) -> Decimal {
        if self.tick_size.is_zero() {
            return raw_price;
        }
        let ticks = (raw_price / self.tick_size).floor();
        ticks * self.tick_size
    }

    /// Valida si una cantidad y precio cumplen los requisitos de minQty, maxQty y minNotional
    pub fn validate(&self, quantity: Decimal, price: Decimal) -> Result<(), String> {
        if quantity < self.min_qty {
            return Err(format!(
                "Cantidad {} es menor al minQty permitido ({}) para {}",
                quantity, self.min_qty, self.symbol
            ));
        }
        if quantity > self.max_qty {
            return Err(format!(
                "Cantidad {} excede el maxQty permitido ({}) para {}",
                quantity, self.max_qty, self.symbol
            ));
        }
        let notional = quantity * price;
        if notional < self.min_notional {
            return Err(format!(
                "Monto nocional {:.2} es menor al minNotional ({}) para {}",
                notional, self.min_notional, self.symbol
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct FilterInfo {
    #[serde(rename = "filterType")]
    pub filter_type: String,
    #[serde(rename = "minPrice")]
    pub min_price: Option<String>,
    #[serde(rename = "maxPrice")]
    pub max_price: Option<String>,
    #[serde(rename = "tickSize")]
    pub tick_size: Option<String>,
    #[serde(rename = "minQty")]
    pub min_qty: Option<String>,
    #[serde(rename = "maxQty")]
    pub max_qty: Option<String>,
    #[serde(rename = "stepSize")]
    pub step_size: Option<String>,
    #[serde(rename = "minNotional")]
    pub min_notional: Option<String>,
    pub notional: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct SymbolInfo {
    pub symbol: String,
    pub status: String,
    pub filters: Vec<FilterInfo>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ExchangeInfoResponse {
    pub symbols: Vec<SymbolInfo>,
}

#[derive(Debug, Clone, Copy)]
pub enum OrderSide {
    Buy,
    Sell,
}

impl OrderSide {
    pub fn as_str(&self) -> &'static str {
        match self {
            OrderSide::Buy => "BUY",
            OrderSide::Sell => "SELL",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum OrderType {
    Limit,
    Market,
}

impl OrderType {
    pub fn as_str(&self) -> &'static str {
        match self {
            OrderType::Limit => "LIMIT",
            OrderType::Market => "MARKET",
        }
    }
}

impl BinanceRestClient {
    /// Inicializa un nuevo cliente REST de Binance
    pub fn new(api_key: String, secret_key: String, base_url: String) -> Self {
        let base_url = base_url.trim_end_matches('/').to_string();
        Self {
            api_key,
            secret_key,
            base_url,
            http_client: HttpClient::new(),
        }
    }

    /// Genera la firma HMAC-SHA256 en formato hexadecimal para una cadena de consulta (query string)
    pub fn sign_query(&self, query: &str) -> Result<String, Box<dyn Error + Send + Sync>> {
        let mut mac = HmacSha256::new_from_slice(self.secret_key.as_bytes())?;
        mac.update(query.as_bytes());
        Ok(hex::encode(mac.finalize().into_bytes()))
    }

    /// Obtiene el timestamp actual del sistema en milisegundos
    fn get_timestamp_ms() -> Result<u64, Box<dyn Error + Send + Sync>> {
        let start = SystemTime::now();
        let since_epoch = start.duration_since(UNIX_EPOCH)?;
        Ok(since_epoch.as_millis() as u64)
    }

    /// Consulta las reglas operativas y filtros oficiales de Binance (GET /api/v3/exchangeInfo)
    pub async fn fetch_exchange_info(
        &self,
    ) -> Result<Vec<SymbolFilter>, Box<dyn Error + Send + Sync>> {
        let url = format!(
            "{}/api/v3/exchangeInfo?symbols=[\"BTCUSDT\",\"ETHBTC\",\"ETHUSDT\"]",
            self.base_url
        );

        let response = self.http_client.get(&url).send().await?;
        if !response.status().is_success() {
            let err_body = response.text().await?;
            return Err(format!("Binance API Error (ExchangeInfo): {}", err_body).into());
        }

        let info: ExchangeInfoResponse = response.json().await?;
        let mut filters = Vec::new();

        for sym in info.symbols {
            let mut sf = SymbolFilter::default_for(&sym.symbol);
            for f in sym.filters {
                match f.filter_type.as_str() {
                    "LOT_SIZE" => {
                        if let Some(ref min_q) = f.min_qty {
                            if let Ok(val) = min_q.parse() {
                                sf.min_qty = val;
                            }
                        }
                        if let Some(ref max_q) = f.max_qty {
                            if let Ok(val) = max_q.parse() {
                                sf.max_qty = val;
                            }
                        }
                        if let Some(ref step) = f.step_size {
                            if let Ok(val) = step.parse() {
                                sf.step_size = val;
                            }
                        }
                    }
                    "PRICE_FILTER" => {
                        if let Some(ref tick) = f.tick_size {
                            if let Ok(val) = tick.parse() {
                                sf.tick_size = val;
                            }
                        }
                    }
                    "MIN_NOTIONAL" | "NOTIONAL" => {
                        if let Some(ref notional_str) =
                            f.min_notional.as_ref().or(f.notional.as_ref())
                        {
                            if let Ok(val) = notional_str.parse() {
                                sf.min_notional = val;
                            }
                        }
                    }
                    _ => {}
                }
            }
            filters.push(sf);
        }

        Ok(filters)
    }

    /// Consulta la información de la cuenta y sus saldos (Petición Firmada GET /api/v3/account)
    pub async fn get_account_info(
        &self,
    ) -> Result<AccountInformation, Box<dyn Error + Send + Sync>> {
        let timestamp = Self::get_timestamp_ms()?;
        let query = format!("timestamp={}&recvWindow=5000", timestamp);
        let signature = self.sign_query(&query)?;

        let url = format!(
            "{}/api/v3/account?{}&signature={}",
            self.base_url, query, signature
        );

        let response = self
            .http_client
            .get(&url)
            .header("X-MBX-APIKEY", &self.api_key)
            .send()
            .await?;

        if !response.status().is_success() {
            let err_body = response.text().await?;
            return Err(format!("Binance API Error (Account): {}", err_body).into());
        }

        let account_info: AccountInformation = response.json().await?;
        Ok(account_info)
    }

    /// Envía una nueva orden de compra/venta a Binance (Petición Firmada POST /api/v3/order)
    pub async fn place_order(
        &self,
        symbol: &str,
        side: OrderSide,
        order_type: OrderType,
        quantity: &str,
        price: Option<&str>,
    ) -> Result<OrderResponse, Box<dyn Error + Send + Sync>> {
        let timestamp = Self::get_timestamp_ms()?;
        let symbol_upper = symbol.to_uppercase();

        let mut query = format!(
            "symbol={}&side={}&type={}&quantity={}&timestamp={}&recvWindow=5000",
            symbol_upper,
            side.as_str(),
            order_type.as_str(),
            quantity,
            timestamp
        );

        if let OrderType::Limit = order_type {
            if let Some(p) = price {
                query.push_str(&format!("&price={}&timeInForce=GTC", p));
            } else {
                return Err("Las órdenes LIMIT requieren especificar un precio.".into());
            }
        }

        let signature = self.sign_query(&query)?;
        let url = format!(
            "{}/api/v3/order?{}&signature={}",
            self.base_url, query, signature
        );

        let response = self
            .http_client
            .post(&url)
            .header("X-MBX-APIKEY", &self.api_key)
            .send()
            .await?;

        if !response.status().is_success() {
            let err_body = response.text().await?;
            return Err(format!("Binance API Error (Order): {}", err_body).into());
        }

        let order_resp: OrderResponse = response.json().await?;
        Ok(order_resp)
    }

    /// Cancela una orden activa en Binance (Petición Firmada DELETE /api/v3/order)
    pub async fn cancel_order(
        &self,
        symbol: &str,
        order_id: u64,
    ) -> Result<OrderResponse, Box<dyn Error + Send + Sync>> {
        let timestamp = Self::get_timestamp_ms()?;
        let query = format!(
            "symbol={}&orderId={}&timestamp={}&recvWindow=5000",
            symbol.to_uppercase(),
            order_id,
            timestamp
        );

        let signature = self.sign_query(&query)?;
        let url = format!(
            "{}/api/v3/order?{}&signature={}",
            self.base_url, query, signature
        );

        let response = self
            .http_client
            .delete(&url)
            .header("X-MBX-APIKEY", &self.api_key)
            .send()
            .await?;

        if !response.status().is_success() {
            let err_body = response.text().await?;
            return Err(format!("Binance API Error (Cancel): {}", err_body).into());
        }

        let cancel_resp: OrderResponse = response.json().await?;
        Ok(cancel_resp)
    }
}
