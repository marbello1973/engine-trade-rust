/// Tipo de orden soportado por la API de Binance (LIMIT / MARKET)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderType {
    Limit,
    Market,
}

impl OrderType {
    /// Devuelve la representación requerida por la API de Binance ("LIMIT" / "MARKET")
    pub fn as_str(&self) -> &'static str {
        match self {
            OrderType::Limit => "LIMIT",
            OrderType::Market => "MARKET",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_binance_order_type_strings() {
        assert_eq!(OrderType::Limit.as_str(), "LIMIT");
        assert_eq!(OrderType::Market.as_str(), "MARKET");
    }
}
