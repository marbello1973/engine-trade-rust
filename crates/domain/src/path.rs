use common::error::EngineError;
use models::symbol::Symbol;

/// Par de la pata 1: compra de BTC con USDT.
pub const LEG1: &str = "BTCUSDT";
/// Par de la pata 2: compra de ETH con BTC.
pub const LEG2: &str = "ETHBTC";
/// Par de la pata 3: venta de ETH por USDT.
pub const LEG3: &str = "ETHUSDT";

/// Identificador canónico del triángulo, usado en auditoría y notificaciones.
pub const PATH_SYMBOL: &str = "BTCUSDT-ETHBTC-ETHUSDT";

/// Representa la ruta de los 3 pares que componen el triángulo de arbitraje.
///
/// **SENTIDO ÚNICO — solo la ruta directa** (USDT → BTC → ETH → USDT).
/// La inversa (USDT → ETH → BTC → USDT) **NO está soportada**: `engine::tick`
/// deriva las tasas con el patrón fijo compra/compra/venta (`1/ask`, `1/ask`,
/// `bid`) y `burst` ejecuta con los símbolos directos hardcodeados. Una
/// inversa "a medias" produciría beneficios falsos — ver tests T8 en
/// `strategy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArbitragePath {
    pub leg1: Symbol,
    pub leg2: Symbol,
    pub leg3: Symbol,
}

impl ArbitragePath {
    /// Devuelve el identificador del triángulo ("BTCUSDT-ETHBTC-ETHUSDT")
    pub fn symbol(&self) -> String {
        format!(
            "{}-{}-{}",
            self.leg1.as_str(),
            self.leg2.as_str(),
            self.leg3.as_str()
        )
    }
}

/// Construye el triángulo por defecto del bot (BTCUSDT → ETHBTC → ETHUSDT).
pub fn default_path() -> Result<ArbitragePath, EngineError> {
    Ok(ArbitragePath {
        leg1: Symbol::new(LEG1)?,
        leg2: Symbol::new(LEG2)?,
        leg3: Symbol::new(LEG3)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_path_matches_canonical_symbol() {
        let path = default_path().expect("triángulo por defecto válido");
        assert_eq!(path.symbol(), PATH_SYMBOL);
    }
}
