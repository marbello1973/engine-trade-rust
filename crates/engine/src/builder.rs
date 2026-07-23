use config::Config;
use logger::Logger;
use storage::Storage;

use crate::Engine;

pub struct EngineBuilder;

impl EngineBuilder {
    pub fn new() -> Self {
        Self {}
    }
    pub fn build(self) -> Engine {
        Engine::new(Config::new(), Logger::new(), Storage::new())
    }
}
