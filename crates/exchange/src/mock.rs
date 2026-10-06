use common::error::EngineError;
use models::{Order, OrderStatus, Symbol};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use std::collections::HashMap;

use crate::{ExecutionClient, MarketDataClient, OrderBookTicker};

/// Cliente simulado en memoria para entorno controlado (Testnet / Mocks).
///
/// A-7: simulación **mínimamente realista** — mantiene saldos por activo y
/// exige saldo suficiente antes de llenar (BUY: saldo del quote; SELL: saldo
/// del base). La comisión taker se cobra sobre el **activo recibido**, igual
/// que en Binance spot (BUY: sobre la base; SELL: sobre el quote), y la orden
/// se rellena al precio que porta la orden.
///
/// No modela slippage, profundidad ni comisión de red: su rol es **detectar
/// errores de negocio** (saldo insuficiente, unidades incorrectas), no emular
/// el libro completo.
#[derive(Debug)]
pub struct MockExchange {
    tickers: HashMap<String, OrderBookTicker>,
    orders: HashMap<String, Order>,
    /// Saldos por activo (USDT, BTC, ETH, ...).
    balances: HashMap<String, Decimal>,
    /// Comisión taker aplicada a cada fill (0.00075 = 0.075% = 7.5 bps).
    taker_fee_rate: Decimal,
}

impl Default for MockExchange {
    fn default() -> Self {
        Self::new()
    }
}

impl MockExchange {
    pub fn new() -> Self {
        Self {
            tickers: HashMap::new(),
            orders: HashMap::new(),
            balances: HashMap::new(),
            taker_fee_rate: dec!(0.00075),
        }
    }

    /// Permitir mostrar precios fictisos para pruebas.
    pub fn set_ticker(&mut self, ticker: OrderBookTicker) {
        self.tickers
            .insert(ticker.symbol.as_str().to_string(), ticker);
    }

    /// Siembra el saldo inicial de un activo antes de simular órdenes
    /// (encadenable).
    pub fn seed_balance(&mut self, asset: &str, amount: Decimal) -> &mut Self {
        self.balances.insert(asset.to_string(), amount);
        self
    }

    /// Fija la comisión taker aplicada a cada fill (encadenable). Debe ser la
    /// MISMA que usa la matemática del motor para que los saldos reconcilien
    /// con el cálculo teórico.
    pub fn with_taker_fee(&mut self, rate: Decimal) -> &mut Self {
        self.taker_fee_rate = rate;
        self
    }

    /// Saldo disponible de un activo (0 si nunca se sembró).
    pub fn balance(&self, asset: &str) -> Decimal {
        self.balances.get(asset).copied().unwrap_or(Decimal::ZERO)
    }

    fn add_balance(&mut self, asset: &str, delta: Decimal) {
        *self.balances.entry(asset.to_string()).or_default() += delta;
    }

    /// Divide el par en `(base, quote)` para las divisas soportadas
    /// (`...USDT` o `...BTC`). `None` si el sufijo no se reconoce.
    fn split_symbol(symbol: &str) -> Option<(&str, &str)> {
        for quote in ["USDT", "BTC"] {
            if let Some(base) = symbol.strip_suffix(quote) {
                if !base.is_empty() {
                    return Some((base, quote));
                }
            }
        }
        None
    }
}

impl MarketDataClient for MockExchange {
    fn get_ticker(&self, symbol: &Symbol) -> Result<OrderBookTicker, EngineError> {
        self.tickers
            .get(symbol.as_str())
            .cloned()
            .ok_or(EngineError::InvalidSymbol)
    }
    fn update_ticker(&mut self, ticker: OrderBookTicker) -> Result<(), EngineError> {
        self.tickers
            .insert(ticker.symbol.as_str().to_string(), ticker);
        Ok(())
    }
}

impl ExecutionClient for MockExchange {
    fn place_order(&mut self, mut order: Order) -> Result<Order, EngineError> {
        let (base, quote) =
            Self::split_symbol(order.symbol().as_str()).ok_or(EngineError::InvalidSymbol)?;
        let qty = order.quantity().value();
        let price = order.price().value();
        let notional = qty * price;
        // Tolerancia mínima (1e-9) solo contra redondeo de `Decimal`: muy por
        // debajo de cualquier tick/step real, no enmascara faltantes reales.
        let tol = dec!(0.000000001);

        match order.side() {
            models::order_side::OrderSide::Buy => {
                // El costo (cantidad × precio) sale del quote y DEBE existir.
                if notional - self.balance(quote) > tol {
                    return Err(EngineError::InsufficientBalance);
                }
                self.add_balance(quote, -notional);
                // Fee cobrado sobre la base recibida (Binance spot BUY).
                self.add_balance(base, qty * (Decimal::ONE - self.taker_fee_rate));
            }
            models::order_side::OrderSide::Sell => {
                // La base vendida DEBE estar en la cartera.
                if qty - self.balance(base) > tol {
                    return Err(EngineError::InsufficientBalance);
                }
                self.add_balance(base, -qty);
                // Fee cobrado sobre el quote recibido (Binance spot SELL).
                self.add_balance(quote, notional * (Decimal::ONE - self.taker_fee_rate));
            }
        }

        order.submit()?;
        order.fill()?;
        self.orders
            .insert(order.symbol().as_str().to_string(), order.clone());
        Ok(order)
    }

    fn get_order_status(&self, symbol: &Symbol) -> Result<OrderStatus, EngineError> {
        self.orders
            .get(symbol.as_str())
            .map(|order| order.status().clone())
            .ok_or(EngineError::InvalidSymbol)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use models::{Price, Quantity, order_side::OrderSide};
    use rust_decimal_macros::dec;

    fn setup_mock() -> MockExchange {
        let mut mock = MockExchange::new();
        let symbol = Symbol::new("BTCUSDT").unwrap();
        let ticker = OrderBookTicker {
            symbol,
            bid_price: Price::new(dec!(50000.0)).unwrap(),
            bid_quantity: Quantity::new(dec!(1.5)).unwrap(),
            ask_price: Price::new(dec!(50010.0)).unwrap(),
            ask_quantity: Quantity::new(dec!(2.0)).unwrap(),
        };
        mock.set_ticker(ticker);
        mock.seed_balance("USDT", dec!(10000.0));
        mock.seed_balance("BTC", dec!(0.5));
        mock
    }

    #[test]
    fn retrieves_ticker_correctly() {
        let mock = setup_mock();
        let symbol = Symbol::new("BTCUSDT").unwrap();
        let ticker = mock.get_ticker(&symbol).unwrap();
        assert_eq!(ticker.bid_price.value(), dec!(50000.0));
        assert_eq!(ticker.ask_price.value(), dec!(50010.0));
    }

    #[test]
    fn places_and_fills_order_in_mock() {
        let mut mock = setup_mock();
        let symbol = Symbol::new("BTCUSDT").unwrap();
        let order = Order::new(
            symbol.clone(),
            Price::new(dec!(50010.0)).unwrap(),
            Quantity::new(dec!(0.1)).unwrap(),
            OrderSide::Buy,
        );
        let executed_order = mock.place_order(order).unwrap();
        assert_eq!(executed_order.status(), &OrderStatus::Filled);

        let status = mock.get_order_status(&symbol).unwrap();
        assert_eq!(status, OrderStatus::Filled);
    }

    /// A-7: el BUY descuenta el quote al precio de la orden y acredita la base
    /// NETA de comisión (fee sobre el activo recibido, como Binance spot).
    #[test]
    fn buy_debits_quote_and_credits_base_net_of_fee() {
        let mut mock = setup_mock(); // fee por defecto 0.00075
        let order = Order::new(
            Symbol::new("BTCUSDT").unwrap(),
            Price::new(dec!(50010.0)).unwrap(),
            Quantity::new(dec!(0.1)).unwrap(),
            OrderSide::Buy,
        );
        mock.place_order(order).unwrap();

        // Costo: 0.1 × 50,010 = 5,001 USDT. Recibido: 0.1 × (1 − 0.00075).
        // La base incluye la siembra de 0.5 BTC del setup.
        assert_eq!(mock.balance("USDT"), dec!(4999.0));
        assert_eq!(mock.balance("BTC"), dec!(0.599925));
    }

    /// A-7: el SELL descuenta la base y acredita el quote NETO de comisión.
    #[test]
    fn sell_debits_base_and_credits_quote_net_of_fee() {
        let mut mock = setup_mock();
        let order = Order::new(
            Symbol::new("BTCUSDT").unwrap(),
            Price::new(dec!(50000.0)).unwrap(),
            Quantity::new(dec!(0.1)).unwrap(),
            OrderSide::Sell,
        );
        mock.place_order(order).unwrap();

        // Recibido: 0.1 × 50,000 × (1 − 0.00075) = 4,996.25 USDT.
        assert_eq!(mock.balance("BTC"), dec!(0.4));
        assert_eq!(mock.balance("USDT"), dec!(14996.25));
    }

    /// A-7: sin saldo suficiente en el quote la compra NO llena y no registra
    /// orden — el error de negocio se detecta antes del fill.
    #[test]
    fn rejects_buy_without_enough_quote_balance() {
        let mut mock = setup_mock();
        let symbol = Symbol::new("BTCUSDT").unwrap();
        // Costo: 1 × 50,010 = 50,010 USDT > 10,000 sembrados.
        let order = Order::new(
            symbol.clone(),
            Price::new(dec!(50010.0)).unwrap(),
            Quantity::new(dec!(1.0)).unwrap(),
            OrderSide::Buy,
        );

        let result = mock.place_order(order);
        assert!(matches!(result, Err(EngineError::InsufficientBalance)));
        // Ni saldo alterado ni orden registrada.
        assert_eq!(mock.balance("USDT"), dec!(10000.0));
        assert!(mock.get_order_status(&symbol).is_err());
    }

    /// A-7: sin saldo suficiente en la base la venta NO llena.
    #[test]
    fn rejects_sell_without_enough_base_balance() {
        let mut mock = setup_mock();
        let symbol = Symbol::new("BTCUSDT").unwrap();
        // Necesita 1 BTC > 0.5 sembrados.
        let order = Order::new(
            symbol.clone(),
            Price::new(dec!(50000.0)).unwrap(),
            Quantity::new(dec!(1.0)).unwrap(),
            OrderSide::Sell,
        );

        let result = mock.place_order(order);
        assert!(matches!(result, Err(EngineError::InsufficientBalance)));
        assert_eq!(mock.balance("BTC"), dec!(0.5));
    }

    /// A-7: la comisión es configurable (with_taker_fee) y se refleja en el
    /// activo recibido.
    #[test]
    fn applies_configured_taker_fee_rate() {
        let mut mock = setup_mock();
        mock.with_taker_fee(dec!(0.001)); // 0.1%
        let order = Order::new(
            Symbol::new("BTCUSDT").unwrap(),
            Price::new(dec!(50010.0)).unwrap(),
            Quantity::new(dec!(0.1)).unwrap(),
            OrderSide::Buy,
        );
        mock.place_order(order).unwrap();

        assert_eq!(mock.balance("BTC"), dec!(0.5999)); // 0.5 sembrados + 0.1 × 0.999
    }
}
