use config::Config;
use engine::Engine;
use exchange::{MockExchange, OrderBookTicker};
use logger::Logger;
use models::{Price, Quantity, Symbol};
use risk::RiskManager;
use rust_decimal_macros::dec;
use storage::Storage;
use strategy::strategy::{ArbitragePath, Strategy};

fn setup_engine() -> (
    Engine<MockExchange, MockExchange>,
    ArbitragePath,
    RiskManager,
) {
    let config = Config::new();
    let logger = Logger::new();
    let storage = Storage::new();
    let strategy = Strategy::default();
    let risk = RiskManager::default();
    let market_data = MockExchange::new();
    // A-7: el simulador exige saldo real para llenar órdenes: se siembra con
    // el capital del test (13.93 USDT) y la MISMA comisión taker que usa la
    // matemática del motor (los saldos reconcilian con la teoría).
    let mut execution = MockExchange::new();
    execution.with_taker_fee(config.trading.taker_fee_rate);
    execution.seed_balance("USDT", dec!(13.93));
    let leg1 = Symbol::new("BTCUSDT").unwrap();
    let leg2 = Symbol::new("ETHBTC").unwrap();
    let leg3 = Symbol::new("ETHUSDT").unwrap();

    let path = ArbitragePath { leg1, leg2, leg3 };

    let mut engine = Engine::new(config, logger, storage, strategy, market_data, execution);

    engine.initialize().expect("Fallo al inicializar el Engine");
    engine.run().expect("Fallo al arrancar el Engine");

    (engine, path, risk)
}

#[test]
fn test_engine_triangular_arbitrage_profitable_cycle() {
    let (mut engine, path, risk) = setup_engine();
    let initial_amount = dec!(13.93);

    // Configurar precios con ineficiencia rentable
    // Pata 1: Comprar BTC con USDT @ 50,000.0 Ask
    engine.market_data_mut().set_ticker(OrderBookTicker {
        symbol: path.leg1.clone(),
        bid_price: Price::new(dec!(49990.0)).unwrap(),
        bid_quantity: Quantity::new(dec!(10.0)).unwrap(),
        ask_price: Price::new(dec!(50000.0)).unwrap(),
        ask_quantity: Quantity::new(dec!(10.0)).unwrap(),
    });

    // Pata 2: Comprar ETH con BTC @ 0.032 Ask
    engine.market_data_mut().set_ticker(OrderBookTicker {
        symbol: path.leg2.clone(),
        bid_price: Price::new(dec!(0.031)).unwrap(),
        bid_quantity: Quantity::new(dec!(100.0)).unwrap(),
        ask_price: Price::new(dec!(0.032)).unwrap(),
        ask_quantity: Quantity::new(dec!(100.0)).unwrap(),
    });

    // Pata 3: Vender ETH por USDT @ 1,650.0 Bid
    engine.market_data_mut().set_ticker(OrderBookTicker {
        symbol: path.leg3.clone(),
        bid_price: Price::new(dec!(1650.0)).unwrap(),
        bid_quantity: Quantity::new(dec!(1000.0)).unwrap(),
        ask_price: Price::new(dec!(1660.0)).unwrap(),
        ask_quantity: Quantity::new(dec!(1000.0)).unwrap(),
    });

    // Ejecutar ciclo
    let result = engine
        .tick(path, initial_amount, &risk)
        .expect("Error durante el tick del engine");

    // Validaciones
    assert!(
        result.is_some(),
        "Se esperaba una ejecución de arbitraje aprobada"
    );
    let exec = result.unwrap();
    assert_eq!(exec.order_leg1.symbol().as_str(), "BTCUSDT");
    assert_eq!(exec.order_leg2.symbol().as_str(), "ETHBTC");
    assert_eq!(exec.order_leg3.symbol().as_str(), "ETHUSDT");
    assert!(
        exec.final_amount > exec.initial_amount,
        "El capital final debe ser mayor al inicial"
    );
    assert!(
        exec.net_profit > dec!(0.0),
        "La ganancia neta debe ser positiva"
    );
}

#[test]
fn test_engine_triangular_arbitrage_no_opportunity() {
    let (mut engine, path, risk) = setup_engine();
    let initial_amount = dec!(13.93);

    // Precios de mercado alineados / sin ineficiencia
    engine.market_data_mut().set_ticker(OrderBookTicker {
        symbol: path.leg1.clone(),
        bid_price: Price::new(dec!(50000.0)).unwrap(),
        bid_quantity: Quantity::new(dec!(10.0)).unwrap(),
        ask_price: Price::new(dec!(50000.0)).unwrap(),
        ask_quantity: Quantity::new(dec!(10.0)).unwrap(),
    });

    engine.market_data_mut().set_ticker(OrderBookTicker {
        symbol: path.leg2.clone(),
        bid_price: Price::new(dec!(0.030)).unwrap(),
        bid_quantity: Quantity::new(dec!(100.0)).unwrap(),
        ask_price: Price::new(dec!(0.030)).unwrap(),
        ask_quantity: Quantity::new(dec!(100.0)).unwrap(),
    });

    engine.market_data_mut().set_ticker(OrderBookTicker {
        symbol: path.leg3.clone(),
        bid_price: Price::new(dec!(1500.0)).unwrap(),
        bid_quantity: Quantity::new(dec!(1000.0)).unwrap(),
        ask_price: Price::new(dec!(1500.0)).unwrap(),
        ask_quantity: Quantity::new(dec!(1000.0)).unwrap(),
    });

    // Ejecutar ciclo
    let result = engine
        .tick(path, initial_amount, &risk)
        .expect("Error durante el tick del engine");

    // Validación
    assert!(
        result.is_none(),
        "No se debía ejecutar orden en un mercado equilibrado"
    );
}
