pub struct Storage;
use common::{error::EngineError, traits::Initializable};

impl Initializable for Storage {
    fn initialize(&mut self) -> Result<(), EngineError> {
        println!("Storage inicializado");
        Ok(())
    }
}

impl Storage {
    pub fn new() -> Self {
        Self {}
    }
}
