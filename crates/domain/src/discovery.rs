//! SEGUNDA ETAPA (§2-§5, §18): descubrimiento de triángulos sobre
//! exchangeInfo.
//!
//! Reglas que impone esta capa:
//! - Dirección **SOPORTADA** por el motor actual: `USDT → A → B → USDT` con
//!   leg1 = BUY `A/quote`, leg2 = BUY `B/A`, leg3 = SELL `B/quote`
//!   (patrón BUY/BUY/SELL y rates `1/ask, 1/ask, bid` — §4/§5).
//! - Si el cruce A/B existe pero en orientación inversa (la pata 2 sería una
//!   VENTA), el candidato se marca [`DirectionStatus::UnsupportedDirection`]
//!   y **no** es ejecutable (§4). La ruta inversa queda para etapa futura.
//! - Todo se deriva de los campos reales `baseAsset`/`quoteAsset` (§2):
//!   aquí **nunca** se concatenan strings para fabricar símbolos — solo se
//!   consultan símbolos que ya existen en el índice.
//! - Sin listas de monedas hardcodeadas (§3): el único "permitido" es el
//!   `quote` que decide el llamador (USDT).
//! - Índice por par (base, quote) construido en un único pase y candidatos
//!   generados recorriendo una sola vez los mercados: sin combinatoria (§18).

use std::collections::{BTreeSet, HashMap};

/// Cotización base del bot: el capital (13.93 USDT) está denominado en USDT,
/// así que es el `quote` que decide qué triángulos son candidatos (§2/§3).
pub const QUOTE_ASSET: &str = "USDT";

/// Mercado normalizado a partir de exchangeInfo (symbol/status/base/quote).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketInfo {
    pub symbol: String,
    pub base_asset: String,
    pub quote_asset: String,
    /// `status == "TRADING"`.
    pub active: bool,
}

/// Estado de dirección de un candidato (§4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectionStatus {
    /// `quote→A→B→quote` evaluable con el patrón BUY/BUY/SELL del motor.
    Supported,
    /// El triángulo existe, pero solo en orientación inversa (§4/§14).
    UnsupportedDirection,
}

impl DirectionStatus {
    /// Razón/etiqueta normalizada (§14/§15).
    pub fn as_str(&self) -> &'static str {
        match self {
            DirectionStatus::Supported => "SUPPORTED",
            DirectionStatus::UnsupportedDirection => "UNSUPPORTED_DIRECTION",
        }
    }
}

/// Triángulo candidato descubierto. Cada `symbol_leg*` existe realmente en
/// exchangeInfo y fue derivado de BASE/QUOTE, no de concatenación.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriangleCandidate {
    pub quote_asset: String,
    /// Primer activo intermedio (se compra con el quote en la pata 1).
    pub asset_a: String,
    /// Segundo activo intermedio (se compra con A en la pata 2).
    pub asset_b: String,
    /// `A/quote` — BUY (leg1).
    pub symbol_leg1: String,
    /// Cruce `B/A` si está soportado; mercado `A/B` invertido si no.
    pub symbol_leg2: String,
    /// `B/quote` — SELL (leg3).
    pub symbol_leg3: String,
    pub status: DirectionStatus,
}

impl TriangleCandidate {
    /// Ruta legible: `"USDT→BTC→ETH→USDT"`.
    pub fn route(&self) -> String {
        format!(
            "{}→{}→{}→{}",
            self.quote_asset, self.asset_a, self.asset_b, self.quote_asset
        )
    }
}

/// Índice O(1) por par `(base, quote)` — §18: construido en un solo pase,
/// solo con mercados activos y sin pares degenerados (base == quote).
#[derive(Debug, Default)]
pub struct MarketIndex {
    by_pair: HashMap<(String, String), String>,
    /// Activos con mercado contra el quote, ordenados (determinismo).
    quote_assets: Vec<String>,
}

impl MarketIndex {
    pub fn build(markets: &[MarketInfo], quote: &str) -> Self {
        let mut by_pair = HashMap::new();
        let mut quote_assets = BTreeSet::new();
        for m in markets {
            if !m.active || m.base_asset == m.quote_asset {
                continue;
            }
            by_pair.insert(
                (m.base_asset.clone(), m.quote_asset.clone()),
                m.symbol.clone(),
            );
            if m.quote_asset == quote {
                quote_assets.insert(m.base_asset.clone());
            }
        }
        Self {
            by_pair,
            quote_assets: quote_assets.into_iter().collect(),
        }
    }

    fn symbol(&self, base: &str, quote: &str) -> Option<&str> {
        self.by_pair
            .get(&(base.to_string(), quote.to_string()))
            .map(|s| s.as_str())
    }

    /// Activos con mercado contra el quote (para diagnósticos/contadores).
    pub fn quote_assets(&self) -> &[String] {
        &self.quote_assets
    }
}

/// Descubre triángulos coherentes (§2) a partir de los mercados activos.
///
/// Para cada cruce `A/B` cuyos dos extremos tienen mercado contra el `quote`:
/// - siempre produce la ruta **soportada** `quote → B → A → quote`
///   (este mercado es la pata 2: base = B, quote = A);
/// - y, si el cruce recíproco `B/A` no existe, también produce la ruta
///   `quote → A → B → quote` marcada [`DirectionStatus::UnsupportedDirection`].
///
/// El resultado se ordena para ser determinista.
pub fn discover_triangles(markets: &[MarketInfo], quote: &str) -> Vec<TriangleCandidate> {
    let index = MarketIndex::build(markets, quote);
    let mut out = Vec::new();

    for m in markets.iter().filter(|m| m.active) {
        let (base, q) = (m.base_asset.as_str(), m.quote_asset.as_str());
        if base == q {
            continue;
        }
        // Sin mercado de cada extremo contra el quote no hay triángulo cerrado.
        let (leg1_from_base, leg1_from_q) =
            match (index.symbol(base, quote), index.symbol(q, quote)) {
                (Some(b), Some(qq)) => (b.to_string(), qq.to_string()),
                _ => continue,
            };

        // 1) Soportada: este mercado es la pata 2 (B=base, A=q) →
        //    ruta quote → A(q) → B(base) → quote; leg1 = A/quote, leg3 = B/quote.
        out.push(TriangleCandidate {
            quote_asset: quote.to_string(),
            asset_a: q.to_string(),
            asset_b: base.to_string(),
            symbol_leg1: leg1_from_q.clone(),
            symbol_leg2: m.symbol.clone(),
            symbol_leg3: leg1_from_base.clone(),
            status: DirectionStatus::Supported,
        });

        // 2) Inversa: ruta quote → A(base) → B(q). Exigiría el cruce B/A
        //    (el mercado recíproco): si no existe, la pata 2 sería una VENTA
        //    y el motor no la soporta (§4).
        if index.symbol(q, base).is_none() {
            out.push(TriangleCandidate {
                quote_asset: quote.to_string(),
                asset_a: base.to_string(),
                asset_b: q.to_string(),
                symbol_leg1: leg1_from_base,
                symbol_leg2: m.symbol.clone(),
                symbol_leg3: leg1_from_q,
                status: DirectionStatus::UnsupportedDirection,
            });
        }
    }

    out.sort_by(|x, y| {
        (&x.asset_a, &x.asset_b, &x.symbol_leg2, &x.status.as_str()).cmp(&(
            &y.asset_a,
            &y.asset_b,
            &y.symbol_leg2,
            &y.status.as_str(),
        ))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn market(symbol: &str, base: &str, quote: &str) -> MarketInfo {
        MarketInfo {
            symbol: symbol.to_string(),
            base_asset: base.to_string(),
            quote_asset: quote.to_string(),
            active: true,
        }
    }

    fn inactive(mut m: MarketInfo) -> MarketInfo {
        m.active = false;
        m
    }

    /// T1 (§19): descubrir BTC/ETH/USDT — la ruta canónica soportada y su
    /// inversa marcada como no soportada, derivadas de BASE/QUOTE reales.
    #[test]
    fn t1_discovers_btc_eth_usdt() {
        let markets = vec![
            market("BTCUSDT", "BTC", "USDT"),
            market("ETHBTC", "ETH", "BTC"),
            market("ETHUSDT", "ETH", "USDT"),
        ];
        let found = discover_triangles(&markets, "USDT");
        assert_eq!(
            found.len(),
            2,
            "candidatos: soportada + inversa no soportada"
        );

        let supported: Vec<_> = found
            .iter()
            .filter(|t| t.status == DirectionStatus::Supported)
            .collect();
        assert_eq!(supported.len(), 1);
        let t = supported[0];
        assert_eq!(t.route(), "USDT→BTC→ETH→USDT");
        assert_eq!(t.symbol_leg1, "BTCUSDT"); // A/USDT — BUY
        assert_eq!(t.symbol_leg2, "ETHBTC"); // B/A — BUY (base ETH, quote BTC)
        assert_eq!(t.symbol_leg3, "ETHUSDT"); // B/USDT — SELL
        assert_eq!(t.asset_a, "BTC");
        assert_eq!(t.asset_b, "ETH");

        let unsupported: Vec<_> = found
            .iter()
            .filter(|t| t.status == DirectionStatus::UnsupportedDirection)
            .collect();
        assert_eq!(unsupported.len(), 1);
        let u = unsupported[0];
        assert_eq!(u.route(), "USDT→ETH→BTC→USDT"); // §16 #2
        assert_eq!(u.symbol_leg1, "ETHUSDT");
        assert_eq!(u.symbol_leg2, "ETHBTC"); // orientación inversa: leg2 = VENTA
        assert_eq!(u.symbol_leg3, "BTCUSDT");
        assert_eq!(u.status.as_str(), "UNSUPPORTED_DIRECTION");
    }

    /// T2 (§19): descubrir XRP/BTC/USDT. Con XRPUSDT + XRPBTC + BTCUSDT la
    /// ruta soportada es `USDT→BTC→XRP→USDT` (XRPBTC tiene XRP de base) y la
    /// ruta `USDT→XRP→BTC→USDT` queda como UNSUPPORTED_DIRECTION (§4).
    #[test]
    fn t2_discovers_xrp_btc_usdt() {
        let markets = vec![
            market("XRPUSDT", "XRP", "USDT"),
            market("XRPBTC", "XRP", "BTC"),
            market("BTCUSDT", "BTC", "USDT"),
        ];
        let found = discover_triangles(&markets, "USDT");

        let supported: Vec<_> = found
            .iter()
            .filter(|t| t.status == DirectionStatus::Supported)
            .collect();
        assert_eq!(supported.len(), 1);
        let t = supported[0];
        assert_eq!(t.route(), "USDT→BTC→XRP→USDT");
        assert_eq!(t.symbol_leg1, "BTCUSDT");
        assert_eq!(t.symbol_leg2, "XRPBTC"); // BUY XRP con BTC
        assert_eq!(t.symbol_leg3, "XRPUSDT"); // SELL XRP por USDT

        let unsupported: Vec<_> = found
            .iter()
            .filter(|t| t.status == DirectionStatus::UnsupportedDirection)
            .collect();
        assert_eq!(unsupported.len(), 1);
        assert_eq!(unsupported[0].route(), "USDT→XRP→BTC→USDT");
        assert_eq!(unsupported[0].status.as_str(), "UNSUPPORTED_DIRECTION");
    }

    /// T3 (§19): ignorar símbolo inactivo — con ETHBTC inactivo ya no hay
    /// cruce entre BTC y ETH: ningún triángulo.
    #[test]
    fn t3_ignores_inactive_symbols() {
        let markets = vec![
            market("BTCUSDT", "BTC", "USDT"),
            inactive(market("ETHBTC", "ETH", "BTC")),
            market("ETHUSDT", "ETH", "USDT"),
        ];
        let found = discover_triangles(&markets, "USDT");
        assert!(
            found.is_empty(),
            "un mercado inactivo no debe formar triángulos: {:?}",
            found
        );
    }

    /// Refuerzo de §3: ningún símbolo descubierto se fabrica por concatenación
    /// — todos existen literalmente en la entrada.
    #[test]
    fn every_discovered_symbol_comes_from_exchange_info() {
        let markets = vec![
            market("BTCUSDT", "BTC", "USDT"),
            market("ETHBTC", "ETH", "BTC"),
            market("ETHUSDT", "ETH", "USDT"),
        ];
        let known: std::collections::HashSet<&str> =
            markets.iter().map(|m| m.symbol.as_str()).collect();
        for t in discover_triangles(&markets, "USDT") {
            assert!(known.contains(t.symbol_leg1.as_str()));
            assert!(known.contains(t.symbol_leg2.as_str()));
            assert!(known.contains(t.symbol_leg3.as_str()));
        }
    }

    /// §18: el índice de activos contra el quote se construye sin combinatoria.
    #[test]
    fn index_lists_quote_assets() {
        let markets = vec![
            market("BTCUSDT", "BTC", "USDT"),
            market("ETHBTC", "ETH", "BTC"),
            market("ETHUSDT", "ETH", "USDT"),
        ];
        let index = MarketIndex::build(&markets, "USDT");
        assert_eq!(index.quote_assets(), ["BTC", "ETH"]);
    }
}
