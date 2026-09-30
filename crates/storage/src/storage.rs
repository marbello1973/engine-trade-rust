use common::{error::EngineError, traits::Initializable};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

// ============================================================================
// 1. ESTRUCTURAS ORIGINALES (compatibilidad con save_record)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArbitrageRecord {
    pub id: u64,
    pub timestamp_epoch_secs: u64,
    pub path_symbol: String,
    pub initial_amount: Decimal,
    pub final_amount: Decimal,
    pub net_profit: Decimal,
}

// ============================================================================
// 2. NUEVAS ESTRUCTURAS DE AUDITORÍA DETALLADA (para log_audit)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AuditEventType {
    BurstCompleted,
    EmergencyRollback,
    FailedExecution,
    BalanceSync,
    EngineStateChange,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderAudit {
    pub leg: u8,
    pub symbol: String,
    pub side: String,
    pub order_type: String,
    pub quantity: String,
    pub order_id: Option<u64>,
    pub status: String,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditRecord {
    pub timestamp_ms: u64,
    pub cycle_number: u64,
    pub event_type: AuditEventType,
    pub path_symbol: String,
    pub initial_capital: Decimal,
    pub final_capital: Decimal,
    pub profit_loss: Decimal,
    pub orders: Vec<OrderAudit>,
    pub notes: String,
}

// ============================================================================
// 3. IMPLEMENTACIÓN UNIFICADA DE STORAGE
// ============================================================================

#[derive(Debug)]
pub struct Storage {
    pub db_path: PathBuf,
    pub audit_file_path: PathBuf,
    pub initialized: bool,
}

impl Default for Storage {
    fn default() -> Self {
        Self::new()
    }
}

impl Initializable for Storage {
    fn initialize(&mut self) -> Result<(), EngineError> {
        if !self.db_path.exists() {
            File::create(&self.db_path).map_err(|_| EngineError::InvalidStateTransition)?;
        }
        if !self.audit_file_path.exists() {
            File::create(&self.audit_file_path).map_err(|_| EngineError::InvalidStateTransition)?;
        }
        self.initialized = true;
        tracing::info!(
            history_path = ?self.db_path,
            audit_path = ?self.audit_file_path,
            "Storage e Historial de Auditoría inicializados correctamente"
        );
        Ok(())
    }
}

impl Storage {
    pub fn new() -> Self {
        let db_path = PathBuf::from("arbitrage_history.jsonl");
        let audit_file_path = PathBuf::from("audit_log.jsonl");
        let initialized = db_path.exists() || audit_file_path.exists();

        Self {
            db_path,
            audit_file_path,
            initialized,
        }
    }

    /// Método original: guarda un resumen simple de ciclo de arbitraje
    pub fn save_record(&self, record: &ArbitrageRecord) -> Result<(), EngineError> {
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

    /// Método nuevo: guarda eventos de auditoría detallados (órdenes, IDs, rollbacks)
    pub fn log_audit(&mut self, record: &AuditRecord) -> Result<(), EngineError> {
        if !self.initialized {
            let _ = File::create(&self.audit_file_path);
            self.initialized = true;
        }

        let json_line =
            serde_json::to_string(record).map_err(|_| EngineError::InvalidStateTransition)?;

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.audit_file_path)
            .map_err(|_| EngineError::InvalidStateTransition)?;

        writeln!(file, "{}", json_line).map_err(|_| EngineError::InvalidStateTransition)?;

        Ok(())
    }

    /// Obtiene el timestamp actual en milisegundos Unix
    pub fn get_timestamp_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }
}
