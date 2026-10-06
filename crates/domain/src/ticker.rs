//! SEGUNDA ETAPA (§6, §14): frescura y validez de los bookTickers.
//!
//! Reglas de §6 aplicadas a cada ticker recibido:
//! - `bid > 0` y `ask > 0`;
//! - `ask >= bid` (coherencia del libro);
//! - cantidades `> 0` (sin ellas no se puede comprobar liquidez, §7);
//! - frescura: no más viejo que `max_age_ms` (motivo `STALE_TICKER`).
//!
//! Los motivos de rechazo usan los códigos de §14. Lógica pura: el reloj lo
//! aporta el llamador (`now_ms`), sin I/O ni dependencias de infraestructura.

use rust_decimal::Decimal;
use std::collections::HashMap;

/// Motivos de rechazo a nivel de ticker (§14).
pub const NO_TICKER: &str = "NO_TICKER";
pub const STALE_TICKER: &str = "STALE_TICKER";
pub const INVALID_TICKER: &str = "INVALID_TICKER";

/// BookTicker normalizado con su marca de recepción.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketTicker {
    pub symbol: String,
    pub bid_price: Decimal,
    pub bid_qty: Decimal,
    pub ask_price: Decimal,
    pub ask_qty: Decimal,
    /// Marca temporal local de recepción (ms epoch).
    pub received_at_ms: u64,
}

impl MarketTicker {
    /// Edad del ticker respecto al reloj indicado (ms; nunca negativa).
    pub fn age_ms(&self, now_ms: u64) -> u64 {
        now_ms.saturating_sub(self.received_at_ms)
    }

    /// §6: valida precios/cantidades y frescura. Devuelve el motivo (§14):
    /// `INVALID_TICKER` (valores no positivos o `ask < bid`) o
    /// `STALE_TICKER` (más viejo que `max_age_ms`).
    pub fn validate(&self, now_ms: u64, max_age_ms: u64) -> Result<(), &'static str> {
        if self.bid_price <= Decimal::ZERO
            || self.ask_price <= Decimal::ZERO
            || self.bid_qty <= Decimal::ZERO
            || self.ask_qty <= Decimal::ZERO
        {
            return Err(INVALID_TICKER);
        }
        if self.ask_price < self.bid_price {
            return Err(INVALID_TICKER);
        }
        if self.age_ms(now_ms) > max_age_ms {
            return Err(STALE_TICKER);
        }
        Ok(())
    }
}

/// Almacén de tickers por símbolo con validación de frescura (§6/§14).
#[derive(Debug, Default)]
pub struct TickerStore {
    tickers: HashMap<String, MarketTicker>,
}

impl TickerStore {
    /// Inserta/sobrescribe el ticker de un símbolo (clave en mayúsculas).
    pub fn update(&mut self, ticker: MarketTicker) {
        self.tickers.insert(ticker.symbol.to_uppercase(), ticker);
    }

    pub fn get(&self, symbol: &str) -> Option<&MarketTicker> {
        self.tickers.get(&symbol.to_uppercase())
    }

    /// Ticker validado o el motivo de rechazo (§14):
    /// ausente → `NO_TICKER`; inválido → `INVALID_TICKER`; viejo → `STALE_TICKER`.
    pub fn validated(
        &self,
        symbol: &str,
        now_ms: u64,
        max_age_ms: u64,
    ) -> Result<&MarketTicker, &'static str> {
        let t = self.get(symbol).ok_or(NO_TICKER)?;
        t.validate(now_ms, max_age_ms)?;
        Ok(t)
    }

    pub fn len(&self) -> usize {
        self.tickers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tickers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    const NOW: u64 = 1_000_000;
    const MAX_AGE: u64 = 5_000;

    fn ticker(symbol: &str) -> MarketTicker {
        MarketTicker {
            symbol: symbol.to_string(),
            bid_price: dec!(100),
            bid_qty: dec!(1),
            ask_price: dec!(100.5),
            ask_qty: dec!(1),
            received_at_ms: NOW,
        }
    }

    /// T4 (§19): falta el ticker para un símbolo → NO_TICKER → NO_EVALUAR.
    #[test]
    fn t4_missing_ticker_rejects_with_reason() {
        let store = TickerStore::default();
        let err = store.validated("ETHBTC", NOW, MAX_AGE).unwrap_err();
        assert_eq!(err, NO_TICKER);
    }

    /// T5 (§19): ask < bid debe rechazarse con una razón concreta.
    #[test]
    fn t5_ask_below_bid_rejects_with_reason() {
        let mut store = TickerStore::default();
        let mut bad = ticker("ETHBTC");
        bad.ask_price = dec!(99); // ask (99) < bid (100): libro incoherente
        store.update(bad);
        let err = store.validated("ETHBTC", NOW, MAX_AGE).unwrap_err();
        assert_eq!(err, INVALID_TICKER);
    }

    /// §6 frescura: exactamente en el límite es válido; un ms más → STALE_TICKER.
    #[test]
    fn freshness_boundary_and_stale() {
        let mut store = TickerStore::default();
        store.update(ticker("BTCUSDT"));
        assert!(store.validated("BTCUSDT", NOW + MAX_AGE, MAX_AGE).is_ok());
        let err = store
            .validated("BTCUSDT", NOW + MAX_AGE + 1, MAX_AGE)
            .unwrap_err();
        assert_eq!(err, STALE_TICKER);
    }

    /// §6/§7: precios o cantidades no positivos → INVALID_TICKER (sin qty no
    /// se puede comprobar liquidez, así que se rechaza en origen).
    #[test]
    fn non_positive_price_or_qty_is_invalid() {
        let casos = [
            (dec!(0), dec!(101), dec!(1), dec!(1)),
            (dec!(100), dec!(0), dec!(1), dec!(1)),
            (dec!(100), dec!(101), dec!(0), dec!(1)),
            (dec!(100), dec!(101), dec!(1), dec!(0)),
        ];
        for (bid, ask, bid_qty, ask_qty) in casos {
            let mut t = ticker("BTCUSDT");
            t.bid_price = bid;
            t.ask_price = ask;
            t.bid_qty = bid_qty;
            t.ask_qty = ask_qty;
            assert_eq!(t.validate(NOW, MAX_AGE), Err(INVALID_TICKER));
        }
    }

    /// El último ticker sobrescribe al anterior (y la clave es case-insensitive).
    #[test]
    fn update_replaces_and_uppercases_symbol() {
        let mut store = TickerStore::default();
        store.update(ticker("ethbtc"));
        assert!(store.get("ETHBTC").is_some());

        let mut newer = ticker("ETHBTC");
        newer.received_at_ms = NOW + 10;
        store.update(newer);
        assert_eq!(store.get("ETHBTC").unwrap().received_at_ms, NOW + 10);
        assert_eq!(store.len(), 1);
    }
}
