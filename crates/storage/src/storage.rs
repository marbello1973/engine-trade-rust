use std::{fs::{File, OpenOptions}, io::Write, path::PathBuf};
use common::{error::EngineError, traits::Initializable};
use rust_decimal::Decimal;

#[derive(Debug, Clone)]
pub struct ArbitrageRecord {
    pub id: u64,
    pub timestamp_epoch_secs: u64,
    pub path_symbol: String,
    pub initial_amount: Decimal,
    pub final_amount: Decimal,
    pub net_profit: Decimal,
}

#[derive(Debug)]
pub struct Storage {
    db_path: PathBuf,
    initialized: bool,
}

impl Default for Storage {
    fn default() -> Self { Self::new() }
}

impl Initializable for Storage {
    fn initialize(&mut self) -> Result<(), EngineError> {
        if !self.db_path.exists() {
            File::create(&self.db_path).map_err(|_| EngineError::InvalidStateTransition)?;
        }
        self.initialized = true;
        tracing::info!(path = ?self.db_path, "Storage inicializado correctamente");       
        Ok(())
    }
}

impl Storage {
    pub fn new() -> Self {
        Self {
            db_path: PathBuf::from("arbitrage_history_jsonl"),
            initialized: false,
        }
    }

    pub fn save_record(&self, record: &ArbitrageRecord) -> Result<(), EngineError>{
        if !self.initialized {
            return Err(EngineError::InvalidStateTransition);
        }

        let line = format!(
            "{{\"id\":{},\"timestamp\":{},\"path\":\"{}\",\"initial\":{},\"final\":{},\"profit\":{}}}\n",
            record.id,
            record.timestamp_epoch_secs,
            record.path_symbol,
            record.initial_amount,
            record.final_amount,
            record.net_profit,
       );

       let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.db_path)
            .map_err(|_| EngineError::InvalidStateTransition)?;

        file.write_all(line.as_bytes())
            .map_err(|_| EngineError::InvalidStateTransition)?;

        Ok(())
    }
}

