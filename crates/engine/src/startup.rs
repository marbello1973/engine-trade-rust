use common::error::EngineError;
use config::Config;
use exchange::{BinanceClient, MockExchange};
use logger::Logger;
use storage::Storage;
use strategy::strategy::Strategy;

pub enum EngineInstance {
    Mock(crate::engine::Engine<MockExchange, MockExchange>),
    Testnet(crate::engine::Engine<BinanceClient, BinanceClient>),
}

/// Construye el motor según el entorno. El `RiskManager` ya **no** se le pasa:
/// lo posee la TUI (dueña del estado de sesión) y se inyecta en cada `tick`.
pub fn create_engine_from_config(
    config: Config,
    logger: Logger,
    storage: Storage,
    strategy: Strategy,
) -> Result<EngineInstance, EngineError> {
    // El motor solo se construye con `BinanceClient` en testnet exacto;
    // cualquier otro entorno (incluido "live") corre sobre `MockExchange`.
    if config::environment::is_testnet(&config.trading.environment) {
        let market_data = BinanceClient::new(
            config.binance.api_key.clone(),
            config.binance.secret_key.clone(),
        );
        let execution = BinanceClient::new(
            config.binance.api_key.clone(),
            config.binance.secret_key.clone(),
        );
        let engine =
            crate::engine::Engine::new(config, logger, storage, strategy, market_data, execution);
        Ok(EngineInstance::Testnet(engine))
    } else {
        let market_data = MockExchange::new();
        // A-7: el simulador exige saldo real para llenar órdenes: se siembra
        // con el capital configurado (TRADING_INITIAL_CAPITAL) y la MISMA
        // comisión taker que usa la matemática del motor.
        let mut execution = MockExchange::new();
        execution.with_taker_fee(config.trading.taker_fee_rate);
        execution.seed_balance("USDT", config.trading.initial_capital);
        let engine =
            crate::engine::Engine::new(config, logger, storage, strategy, market_data, execution);
        Ok(EngineInstance::Mock(engine))
    }
}
