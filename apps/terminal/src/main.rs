use common::error::EngineError;
use engine::Engine;

fn main() -> Result<(), EngineError> {
    let mut engine = Engine::builder().build();
    engine.initialize()?;
    engine.run()?;
    println!("Estado actual: {:?}", engine.state());
    Ok(())
}
