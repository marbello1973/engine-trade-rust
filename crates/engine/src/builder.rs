use config::Config;
use exchange::{ExecutionClient, MarketDataClient, MockExchange};
use logger::Logger;
use risk::Risk;
use storage::Storage;
use strategy::strategy::Strategy;

use crate::Engine;


pub struct EngineBuilder<M = MockExchange, E = MockExchange>
where 
    M: MarketDataClient, 
    E: ExecutionClient,
    {
        config: Option<Config>,
        logger: Option<Logger>,
        storage: Option<Storage>,
        strategy: Option<Strategy>,
        risk: Option<Risk>,
        market_data: Option<M>,
        execution: Option<E>,
    }

impl Default for EngineBuilder<MockExchange, MockExchange> {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineBuilder<MockExchange, MockExchange> {
    pub fn new() -> Self {
        Self {
            config: None,
            logger: None,
            storage: None,
            strategy: None,
            risk: None,
            market_data: None,
            execution: None,            
        }
    }
}

impl<M, E> EngineBuilder<M, E> where M: MarketDataClient, E: ExecutionClient {
    pub fn with_config(mut self, config: Config) -> Self {
        self.config = Some(config);
        self
    }

    pub fn with_logger(mut self, logger: Logger) -> Self{
        self.logger = Some(logger);
        self
    }

    pub fn with_storage(mut self, storage: Storage) -> Self {
        self.storage = Some(storage);
        self
    }

    pub fn with_strategy(mut self, strategy: Strategy) -> Self{
        self.strategy = Some(strategy);
        self
    }
    
    pub fn with_risk(mut self, risk: Risk) -> Self {
        self.risk = Some(risk);
        self
    }

    pub fn with_market_data(mut self, market_data: M) -> Self {
        self.market_data = Some(market_data);
        self
    }

    pub fn with_execution(mut self, execution: E) -> Self {
        self.execution = Some(execution);
        self
    }

}

impl EngineBuilder<MockExchange, MockExchange> {
    pub fn build(self) -> Engine<MockExchange, MockExchange> {
        Engine::new(
            self.config.unwrap_or_else(|| Config::new()), 
            self.logger.unwrap_or_else(|| Logger::new()), 
            self.storage.unwrap_or_else(|| Storage::new()), 
            self.strategy.unwrap_or_default(), 
            self.risk.unwrap_or_default(), 
            self.market_data.unwrap_or_default(), 
            self.execution.unwrap_or_default(),
        )
    }
}