use serde::{Deserialize, Serialize};
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::Sha256;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Book { symbol: String, bid_price: String, ask_price: String }

#[derive(Serialize)]
struct Edge { forward: f64, reverse: f64 }

/// Neto en % tras tres comisiones taker.
fn net(gross: f64, fee: f64) -> f64 { (gross * (1.0 - fee).powi(3) - 1.0) * 100.0 }

#[tauri::command]
async fn scan(fee_pct: f64) -> Result<Edge, String> {
    let url = r#"https://api.binance.com/api/v3/ticker/bookTicker?symbols=["BTCUSDT","ETHBTC","ETHUSDT"]"#;
    let client = reqwest::Client::builder().timeout(Duration::from_secs(5)).build().map_err(|e| e.to_string())?;
    let books: Vec<Book> = client.get(url).send().await.and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    let get = |s: &str| -> Result<(f64, f64), String> {
        let b = books.iter().find(|b| b.symbol == s).ok_or("falta un par")?;
        let p = |v: &str| v.parse::<f64>().ok().filter(|x| *x > 0.0).ok_or("precio inválido".to_string());
        Ok((p(&b.bid_price)?, p(&b.ask_price)?))
    };
    let (btc, ethbtc, eth) = (get("BTCUSDT")?, get("ETHBTC")?, get("ETHUSDT")?);
    let fee = fee_pct / 100.0;
    Ok(Edge {
        forward: net(eth.0 / (btc.1 * ethbtc.1), fee),
        reverse: net(ethbtc.0 * btc.0 / eth.1, fee),
    })
}

#[derive(Serialize)]
struct Asset { asset: String, free: f64, locked: f64, usdt: Option<f64> }

/// Saldos de la cuenta. Rechaza claves que puedan operar o retirar.
#[tauri::command]
async fn balances(key: String, secret: String) -> Result<Vec<Asset>, String> {
    let perms = signed(&key, &secret, "/sapi/v1/account/apiRestrictions").await?;
    for p in ["enableWithdrawals", "enableSpotAndMarginTrading", "enableInternalTransfer", "enableMargin", "enableFutures"] {
        if perms[p].as_bool() != Some(false) {
            return Err(format!("Usa una clave de SOLO LECTURA (permiso activo: {p})"));
        }
    }
    let acc = signed(&key, &secret, "/api/v3/account").await?;
    let prices: Value = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().map_err(|e| e.to_string())?
        .get("https://api.binance.com/api/v3/ticker/price").send().await.and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    let price = |asset: &str| -> Option<f64> {
        if asset == "USDT" { return Some(1.0); }
        let symbol = format!("{asset}USDT");
        prices.as_array()?.iter().find(|p| p["symbol"] == symbol.as_str())?["price"].as_str()?.parse().ok()
    };
    let num = |v: &Value| v.as_str().and_then(|x| x.parse::<f64>().ok()).ok_or("saldo ilegible");
    let mut list = Vec::new();
    for b in acc["balances"].as_array().ok_or("respuesta sin saldos")? {
        let (free, locked) = (num(&b["free"])?, num(&b["locked"])?);
        if free + locked > 0.0 {
            let asset = b["asset"].as_str().ok_or("activo sin nombre")?.to_string();
            let usdt = price(&asset).map(|p| p * (free + locked));
            list.push(Asset { asset, free, locked, usdt });
        }
    }
    list.sort_by(|a, b| b.usdt.unwrap_or(-1.0).total_cmp(&a.usdt.unwrap_or(-1.0)));
    Ok(list)
}

async fn signed(key: &str, secret: &str, path: &str) -> Result<Value, String> {
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_millis();
    let query = format!("timestamp={ts}&recvWindow=5000");
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.trim().as_bytes()).map_err(|e| e.to_string())?;
    mac.update(query.as_bytes());
    let url = format!("https://api.binance.com{path}?{query}&signature={}", hex::encode(mac.finalize().into_bytes()));
    let client = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().map_err(|e| e.to_string())?;
    let res = client.get(url).header("X-MBX-APIKEY", key.trim()).send().await.map_err(|e| e.without_url().to_string())?;
    let status = res.status();
    let body: Value = res.json().await.map_err(|e| e.without_url().to_string())?;
    if status.is_success() { Ok(body) } else { Err(format!("Binance: {}", body["msg"])) }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![scan, balances])
        .run(tauri::generate_context!())
        .expect("error al iniciar");
}
