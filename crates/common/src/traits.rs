use crate::error::EngineError;

pub trait Initializable {
    fn initialize(&mut self) -> Result<(), EngineError>;
}
