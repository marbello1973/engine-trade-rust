use common::error::EngineError;
use config::Config;
use exchange::{BinanceClient, MockExchange};
use logger::Logger;
use risk::Risk;
use storage::Storage;
use strategy::strategy::Strategy;

pub enum EngineInstance {
    Mock(crate::engine::Engine<MockExchange, MockExchange>),
    Testnet(crate::engine::Engine<BinanceClient, BinanceClient>),
}

pub fn create_engine_from_config(
    config: Config,
    logger: Logger,
    storage: Storage,
    strategy: Strategy,
    risk: Risk,
) -> Result<EngineInstance, EngineError> {
    match config.trading.environment.to_lowercase().as_str() { 
        "testnet" => { 
            let market_data = BinanceClient::new( 
                config.binance.api_key.clone(), 
                config.binance.secret_key.clone(), 
            ); 
            let execution = BinanceClient::new(
                 config.binance.api_key.clone(), 
                 config.binance.secret_key.clone(), 
            ); let engine = crate::engine::Engine::new( 
                config, logger, storage, strategy, risk, market_data, execution, 
            ); 
            Ok(EngineInstance::Testnet(engine)) 
        } _ => { 
            let market_data = MockExchange::new(); 
            let execution = MockExchange::new(); 
            let engine = crate::engine::Engine::new( 
                config, logger, storage, strategy, risk, market_data, execution, 
            ); 
            Ok(EngineInstance::Mock(engine)) 
        } 
    }
}