use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};

/// Representa los filtros operativos de un par en Binance (LOT_SIZE, PRICE_FILTER, MIN_NOTIONAL).
/// Regla pura de dominio: sin I/O, se pobla desde los DTOs de `exchange::fetch_exchange_info`.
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

    /// Valida si una cantidad y precio cumplen los requisitos de minQty, maxQty y minNotional.
    /// Devuelve el motivo tipado (SEGUNDA ETAPA §14: el escáner registra razones
    /// claras de rechazo sin parsear strings).
    pub fn validate(&self, quantity: Decimal, price: Decimal) -> Result<(), FilterError> {
        if quantity < self.min_qty {
            return Err(FilterError::MinQty);
        }
        if quantity > self.max_qty {
            return Err(FilterError::MaxQty);
        }
        let notional = quantity * price;
        if notional < self.min_notional {
            return Err(FilterError::MinNotional);
        }
        Ok(())
    }
}

/// Motivo por el que una cantidad incumple los filtros de un símbolo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterError {
    /// Cantidad por debajo de minQty (típico: tras el floor de stepSize la
    /// cantidad queda por debajo de lo representable/mínimo).
    MinQty,
    /// Cantidad por encima de maxQty.
    MaxQty,
    /// Notional (cantidad × precio) por debajo de minNotional.
    MinNotional,
}

impl std::fmt::Display for FilterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FilterError::MinQty => write!(f, "cantidad por debajo de minQty"),
            FilterError::MaxQty => write!(f, "cantidad por encima de maxQty"),
            FilterError::MinNotional => write!(f, "notional por debajo de minNotional"),
        }
    }
}

/// Desviación **adversa** (ratio en formato decimal: 0.005 = 0.5%) entre el
/// precio esperado de una pata al hacer sizing y el precio medio real de
/// ejecución de la orden:
/// - Compra (BUY): adverso si se paga MÁS de lo esperado → `(real − esperado) / esperado`
/// - Venta (SELL): adverso si se recibe MENOS de lo esperado → `(esperado − real) / esperado`
///
/// Un fill **a favor** del esperado devuelve `0` (no es pérdida; no debe abortar
/// la ráfaga). Si el precio esperado no es válido devuelve `Decimal::MAX`
/// (fail-safe: sin precio con qué comparar no se aprueba el fill).
/// Regla pura de dominio: todo en `Decimal`, sin f64. (A-1)
pub fn slippage_ratio(expected: Decimal, actual: Decimal, is_buy: bool) -> Decimal {
    if expected <= Decimal::ZERO {
        return Decimal::MAX;
    }
    let diff = if is_buy {
        actual - expected
    } else {
        expected - actual
    };
    if diff <= Decimal::ZERO {
        Decimal::ZERO
    } else {
        diff / expected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_quantity_to_step_size_floor() {
        let f = SymbolFilter::default_for("BTCUSDT"); // stepSize 0.00001
        assert_eq!(f.normalize_quantity(dec!(0.123456)), dec!(0.12345));
    }

    #[test]
    fn validates_min_notional() {
        let f = SymbolFilter::default_for("BTCUSDT"); // minNotional 5
        assert_eq!(
            f.validate(dec!(0.0001), dec!(100.0)),
            Err(FilterError::MinNotional),
            "0.01 USDT de notional < 5 → motivo tipado MinNotional"
        );
        assert!(f.validate(dec!(1.0), dec!(100.0)).is_ok());
    }

    /// Motivos tipados de rechazo de cantidad (§14: razones claras).
    #[test]
    fn classifies_filter_errors() {
        let f = SymbolFilter::default_for("BTCUSDT"); // min 0.00001, max 9000, notional 5
        assert_eq!(
            f.validate(dec!(0.0), dec!(100000.0)),
            Err(FilterError::MinQty)
        );
        assert_eq!(
            f.validate(dec!(10000.0), dec!(100000.0)),
            Err(FilterError::MaxQty)
        );
    }

    /// A-1: el límite de tolerancia es `<=` (0.005 = 0.5%): exactamente en el
    /// límite se acepta, un punto por encima se rechaza, y los fills a favor
    /// del esperado nunca cuentan como pérdida.
    #[test]
    fn slippage_ratio_boundary_and_direction() {
        // Compra con desvío exactamente en el límite → dentro de tolerancia
        let en_limite = slippage_ratio(dec!(100.0), dec!(100.5), true);
        assert_eq!(en_limite, dec!(0.005));
        assert!(en_limite <= dec!(0.005));

        // Compra un punto por encima (0.0050001 = 0.50001%) → supera
        let excede = slippage_ratio(dec!(100.0), dec!(100.50001), true);
        assert_eq!(excede, dec!(0.0050001));
        assert!(excede > dec!(0.005));

        // Compra a favor (paga menos) → 0, no aborta
        assert_eq!(slippage_ratio(dec!(100.0), dec!(99.0), true), Decimal::ZERO);

        // Venta adversa (recibe menos) y venta a favor (recibe más)
        assert_eq!(slippage_ratio(dec!(100.0), dec!(99.5), false), dec!(0.005));
        assert_eq!(
            slippage_ratio(dec!(100.0), dec!(101.0), false),
            Decimal::ZERO
        );

        // Precio esperado inválido → desvío superado (fail-safe)
        assert_eq!(slippage_ratio(dec!(0.0), dec!(100.0), true), Decimal::MAX);
    }
}
