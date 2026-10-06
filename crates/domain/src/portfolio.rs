use rust_decimal::Decimal;

/// Valor total del portfolio (USDT líquido + BTC + ETH + otras divisas en USD)
/// a partir de los precios spot de BTC y ETH.
pub fn total_value(
    usdt: Decimal,
    btc: Decimal,
    eth: Decimal,
    other_usd: Decimal,
    btc_price: Decimal,
    eth_price: Decimal,
) -> Decimal {
    usdt + (btc * btc_price) + (eth * eth_price) + other_usd
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn sums_balances_valued_at_spot_prices() {
        let total = total_value(
            dec!(500.0),
            dec!(0.01),
            dec!(0.5),
            dec!(10.0),
            dec!(100000.0),
            dec!(5000.0),
        );
        // 500 + 1000 + 2500 + 10
        assert_eq!(total, dec!(4010.0));
    }
}
