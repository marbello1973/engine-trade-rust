use hmac::{Hmac, KeyInit, Mac};
use reqwest::Client as HttpClient;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::error::Error;
use std::time::Duration;

// Tipos unificados: los define el dominio/modelos y aquí solo se re-exportan
// para mantener la API pública `exchange::{OrderSide, OrderType, SymbolFilter}`.
pub use domain::rules::SymbolFilter;
pub use models::order_side::OrderSide;
pub use models::order_type::OrderType;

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
    pub price: String,
    #[serde(rename = "origQty")]
    pub orig_qty: String,
    #[serde(rename = "executedQty")]
    pub executed_qty: String,
    /// Quote gastado/recibido por la ejecución (el typo lo pone la propia API de
    /// Binance). En órdenes MARKET el campo `price` llega "0": el precio medio
    /// real es `cummulativeQuoteQty / executedQty` (base del cálculo de slippage A-1).
    #[serde(rename = "cummulativeQuoteQty")]
    pub cummulative_quote_qty: String,
    pub status: String,
    /// GET /api/v3/order no incluye `transactTime` (solo el POST) y en órdenes
    /// MARKET puede omitir `timeInForce`: ambos con default para poder parsear
    /// la respuesta de la consulta de estado (PASO 2).
    #[serde(rename = "transactTime", default)]
    pub transact_time: u64,
    #[serde(rename = "timeInForce", default)]
    pub time_in_force: Option<String>,
    #[serde(rename = "type")]
    pub order_type: String,
    pub side: String,
}

/// Fila de GET /api/v3/myTrades: fuente REAL de la comisión de un fill
/// (`commission` + `commissionAsset`) y de su precio/qty ejecutados (PASO 2).
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TradeFill {
    pub symbol: String,
    #[serde(rename = "orderId")]
    pub order_id: u64,
    #[serde(rename = "tradeId")]
    pub trade_id: u64,
    pub price: String,
    pub qty: String,
    #[serde(rename = "quoteQty")]
    pub quote_qty: String,
    pub commission: String,
    #[serde(rename = "commissionAsset")]
    pub commission_asset: String,
    #[serde(rename = "time")]
    pub time_ms: u64,
    pub buyer: bool,
    pub maker: bool,
}

/// Filtro individual crudo devuelto por /api/v3/exchangeInfo (DTO de transporte)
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
    /// Activo base real del par (§2 de la segunda etapa).
    #[serde(rename = "baseAsset")]
    pub base_asset: String,
    /// Activo de cotización real del par (§2 de la segunda etapa).
    #[serde(rename = "quoteAsset")]
    pub quote_asset: String,
    pub filters: Vec<FilterInfo>,
}

impl SymbolInfo {
    /// `status == "TRADING"`: condición de actividad del mercado (§3).
    pub fn is_trading(&self) -> bool {
        self.status.eq_ignore_ascii_case("TRADING")
    }

    /// Normaliza al modelo puro del descubridor (`domain::discovery`).
    /// La conversión parte siempre de los campos reales de exchangeInfo
    /// (§2: verificación con baseAsset/quoteAsset, nunca por concatenación).
    pub fn to_market_info(&self) -> domain::discovery::MarketInfo {
        domain::discovery::MarketInfo {
            symbol: self.symbol.clone(),
            base_asset: self.base_asset.clone(),
            quote_asset: self.quote_asset.clone(),
            active: self.is_trading(),
        }
    }

    /// Convierte los filtros raw de exchangeInfo (LOT_SIZE, PRICE_FILTER,
    /// MIN_NOTIONAL/NOTIONAL) al `SymbolFilter` del dominio. Si un símbolo
    /// no trae cierto filtro, se conserva el default del símbolo.
    pub fn to_symbol_filter(&self) -> domain::rules::SymbolFilter {
        let mut sf = domain::rules::SymbolFilter::default_for(&self.symbol);
        for f in &self.filters {
            match f.filter_type.as_str() {
                "LOT_SIZE" => {
                    if let Some(min_q) = &f.min_qty
                        && let Ok(val) = min_q.parse()
                    {
                        sf.min_qty = val;
                    }
                    if let Some(max_q) = &f.max_qty
                        && let Ok(val) = max_q.parse()
                    {
                        sf.max_qty = val;
                    }
                    if let Some(step) = &f.step_size
                        && let Ok(val) = step.parse()
                    {
                        sf.step_size = val;
                    }
                }
                "PRICE_FILTER" => {
                    if let Some(tick) = &f.tick_size
                        && let Ok(val) = tick.parse()
                    {
                        sf.tick_size = val;
                    }
                }
                "MIN_NOTIONAL" | "NOTIONAL" => {
                    if let Some(notional_str) = f.min_notional.as_ref().or(f.notional.as_ref())
                        && let Ok(val) = notional_str.parse()
                    {
                        sf.min_notional = val;
                    }
                }
                _ => {}
            }
        }
        sf
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ExchangeInfoResponse {
    pub symbols: Vec<SymbolInfo>,
}

impl BinanceRestClient {
    /// Inicializa un nuevo cliente REST de Binance
    pub fn new(api_key: String, secret_key: String, base_url: String) -> Self {
        let base_url = base_url.trim_end_matches('/').to_string();
        Self {
            api_key,
            secret_key,
            base_url,
            http_client: HttpClient::builder().timeout(Duration::from_secs(10)).build().expect("cliente HTTP"),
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
        Ok(common::time::now_ms())
    }

    /// Descarga exchangeInfo **completo** (GET /api/v3/exchangeInfo) — segunda
    /// etapa §2: todos los símbolos con `status`/`baseAsset`/`quoteAsset` y sus
    /// filtros, para descubrir triángulos y poblar los `SymbolFilter`.
    pub async fn fetch_exchange_info(
        &self,
    ) -> Result<Vec<SymbolInfo>, Box<dyn Error + Send + Sync>> {
        let url = format!("{}/api/v3/exchangeInfo", self.base_url);

        let response = self.http_client.get(&url).send().await?;
        if !response.status().is_success() {
            let err_body = response.text().await?;
            return Err(format!("Binance API Error (ExchangeInfo): {}", err_body).into());
        }

        let info: ExchangeInfoResponse = response.json().await?;
        Ok(info.symbols)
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
        let client_id = format!(
            "etr{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()
        );
        query.push_str(&format!("&newClientOrderId={client_id}"));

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

        let sent = self
            .http_client
            .post(&url)
            .header("X-MBX-APIKEY", &self.api_key)
            .send()
            .await;

        // Un rechazo 4xx es definitivo. Un fallo de red, un 5xx o una respuesta
        // ilegible NO dicen si la orden entró: se consulta por su ID, sin reenviar.
        let cause = match sent {
            Ok(r) if r.status().is_success() => match r.json::<OrderResponse>().await {
                Ok(order) => return Ok(order),
                Err(e) => e.without_url().to_string(),
            },
            Ok(r) if r.status().is_client_error() && r.status().as_u16() != 408 => {
                return Err(format!("Binance API Error (Order): {}", r.text().await?).into());
            }
            Ok(r) => format!("HTTP {}", r.status()),
            Err(e) => e.without_url().to_string(),
        };

        for _ in 0..4 {
            tokio::time::sleep(Duration::from_millis(750)).await;
            if let Ok(order) = self.get_order_by_client_id(&symbol_upper, &client_id).await {
                return Ok(order);
            }
        }
        Err(format!("ESTADO DESCONOCIDO de la orden {client_id} ({cause}): revisa Binance antes de operar").into())
    }

    async fn get_order_by_client_id(
        &self,
        symbol: &str,
        client_id: &str,
    ) -> Result<OrderResponse, Box<dyn Error + Send + Sync>> {
        let timestamp = Self::get_timestamp_ms()?;
        let query = format!("symbol={symbol}&origClientOrderId={client_id}&timestamp={timestamp}&recvWindow=5000");
        let signature = self.sign_query(&query)?;
        let url = format!("{}/api/v3/order?{query}&signature={signature}", self.base_url);
        let response = self.http_client.get(&url).header("X-MBX-APIKEY", &self.api_key).send().await?;
        Ok(response.error_for_status()?.json().await?)
    }

    /// PASO 2 — Consulta el estado final de una orden enviada
    /// (Petición Firmada GET /api/v3/order). Devuelve `status`, `executedQty`,
    /// `cummulativeQuoteQty` y `origQty` reales según Binance.
    pub async fn get_order(
        &self,
        symbol: &str,
        order_id: u64,
    ) -> Result<OrderResponse, Box<dyn Error + Send + Sync>> {
        let timestamp = Self::get_timestamp_ms()?;
        let symbol_upper = symbol.to_uppercase();
        let query = format!(
            "symbol={}&orderId={}&timestamp={}&recvWindow=5000",
            symbol_upper, order_id, timestamp
        );
        let signature = self.sign_query(&query)?;
        let url = format!(
            "{}/api/v3/order?{}&signature={}",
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
            return Err(format!("Binance API Error (GetOrder): {}", err_body).into());
        }

        let order_resp: OrderResponse = response.json().await?;
        Ok(order_resp)
    }

    /// PASO 2 — Trades reales de una orden (Petición Firmada GET
    /// /api/v3/myTrades): fuente REAL de la comisión (`commission` +
    /// `commissionAsset`) registrada por cada fill de la orden.
    pub async fn get_my_trades(
        &self,
        symbol: &str,
        order_id: u64,
    ) -> Result<Vec<TradeFill>, Box<dyn Error + Send + Sync>> {
        let timestamp = Self::get_timestamp_ms()?;
        let symbol_upper = symbol.to_uppercase();
        let query = format!(
            "symbol={}&orderId={}&timestamp={}&recvWindow=5000",
            symbol_upper, order_id, timestamp
        );
        let signature = self.sign_query(&query)?;
        let url = format!(
            "{}/api/v3/myTrades?{}&signature={}",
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
            return Err(format!("Binance API Error (MyTrades): {}", err_body).into());
        }

        let fills: Vec<TradeFill> = response.json().await?;
        Ok(fills)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SEGUNDA ETAPA §2: exchangeInfo debe aportar baseAsset/quoteAsset y
    /// status para verificar las relaciones reales del triángulo.
    #[test]
    fn parses_base_quote_and_status_from_exchange_info() {
        let json = r#"{
            "symbols": [
                {
                    "symbol": "ETHBTC",
                    "status": "TRADING",
                    "baseAsset": "ETH",
                    "quoteAsset": "BTC",
                    "filters": []
                }
            ]
        }"#;
        let info: ExchangeInfoResponse = serde_json::from_str(json).unwrap();
        let m = info.symbols[0].to_market_info();
        assert_eq!(m.symbol, "ETHBTC");
        assert_eq!(m.base_asset, "ETH");
        assert_eq!(m.quote_asset, "BTC");
        assert!(m.active, "TRADING debe dar mercado activo");
    }

    /// §3: un símbolo que no está en TRADING no debe formar triángulos.
    #[test]
    fn non_trading_status_marks_market_inactive() {
        let json = r#"{
            "symbols": [
                {
                    "symbol": "ETHBTC",
                    "status": "BREAK",
                    "baseAsset": "ETH",
                    "quoteAsset": "BTC",
                    "filters": []
                }
            ]
        }"#;
        let info: ExchangeInfoResponse = serde_json::from_str(json).unwrap();
        assert!(!info.symbols[0].to_market_info().active);
        assert!(!info.symbols[0].is_trading());
    }

    /// PASO 2: la respuesta de GET /api/v3/order NO incluye `transactTime`
    /// (y en MARKET puede omitir `timeInForce`): debe seguir parseando para
    /// poder comprobar el estado final de la orden.
    #[test]
    fn parses_order_query_response_without_transact_time() {
        let json = r#"{
            "symbol": "BTCUSDT",
            "orderId": 123456,
            "clientOrderId": "abc",
            "price": "0",
            "origQty": "0.00011",
            "executedQty": "0.00011",
            "cummulativeQuoteQty": "13.2000132",
            "status": "FILLED",
            "type": "MARKET",
            "side": "BUY"
        }"#;
        let order: OrderResponse = serde_json::from_str(json).unwrap();
        assert_eq!(order.order_id, 123456);
        assert_eq!(order.status, "FILLED");
        assert_eq!(order.executed_qty, "0.00011");
        assert_eq!(order.transact_time, 0, "transactTime ausente = default 0");
        assert!(order.time_in_force.is_none());
    }

    /// PASO 2: myTrades aporta commission + commissionAsset reales por fill.
    #[test]
    fn parses_my_trades_commission() {
        let json = r#"[{
            "symbol": "BTCUSDT",
            "orderId": 123456,
            "tradeId": 777,
            "price": "120000.12",
            "qty": "0.00011",
            "quoteQty": "13.2000132",
            "commission": "0.000000011",
            "commissionAsset": "BTC",
            "time": 1760000000000,
            "buyer": true,
            "maker": false
        }]"#;
        let fills: Vec<TradeFill> = serde_json::from_str(json).unwrap();
        assert_eq!(fills.len(), 1);
        assert_eq!(fills[0].commission, "0.000000011");
        assert_eq!(fills[0].commission_asset, "BTC");
        assert_eq!(fills[0].order_id, 123456);
    }
}
