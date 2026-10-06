//! Helpers para interpretar la cadena de entorno (`TRADING_ENVIRONMENT`).
//! Único lugar donde se define qué significa "live", "testnet" o "API real",
//! para no repetir comprobaciones `to_lowercase().contains(...)` por el código.

/// ¿Entorno "live" (mainnet)? Coincidencia parcial, como la usan los títulos de la TUI.
pub fn is_live(environment: &str) -> bool {
    environment.to_lowercase().contains("live")
}

/// ¿Entorno testnet? Coincidencia **exacta** tras minúsculas: así lo exigen la
/// validación fail-fast de `Config::initialize` y el arranque del `Engine`.
pub fn is_testnet(environment: &str) -> bool {
    environment.to_lowercase() == "testnet"
}

/// ¿El entorno habla con la API firmada de Binance (testnet o live)?
/// Coincidencia parcial en ambos, como el arranque del cliente REST/WebSocket.
pub fn uses_real_api(environment: &str) -> bool {
    let env = environment.to_lowercase();
    env.contains("testnet") || env.contains("live")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_environments() {
        assert!(is_live("live"));
        assert!(is_live("LIVE"));
        assert!(!is_live("testnet"));

        assert!(is_testnet("testnet"));
        assert!(is_testnet("Testnet"));
        assert!(!is_testnet("testnet-beta"));

        assert!(uses_real_api("live"));
        assert!(uses_real_api("testnet"));
        assert!(uses_real_api("TESTNET-BETA"));
        assert!(!uses_real_api("mock"));
    }
}
