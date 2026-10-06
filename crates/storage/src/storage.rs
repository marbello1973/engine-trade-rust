use common::{error::EngineError, traits::Initializable};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OrderAudit {
    pub leg: u8,
    pub symbol: String,
    pub side: String,
    pub order_type: String,
    /// Cantidad SOLICITADA (antes de conocer el fill real).
    pub quantity: String,
    pub order_id: Option<u64>,
    pub status: String,
    pub error_message: Option<String>,
    // --- PASO 2: datos reales del fill (los registros antiguos de
    // audit_log.jsonl no los traen → default a None) ---
    /// Cantidad realmente ejecutada (`executedQty` final).
    #[serde(default)]
    pub executed_qty: Option<String>,
    /// Precio medio real = `cummulativeQuoteQty / executedQty`.
    #[serde(default)]
    pub avg_fill_price: Option<String>,
    /// Comisión REAL leída de myTrades (p. ej. "0.000000011").
    #[serde(default)]
    pub commission: Option<String>,
    /// Activo en el que se cobró la comisión (BTC/ETH/BNB/USDT...).
    #[serde(default)]
    pub commission_asset: Option<String>,
    /// Timestamp de confirmación final del fill (epoch ms).
    #[serde(default)]
    pub filled_at_ms: Option<u64>,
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

/// Métricas consolidadas de audit_log.jsonl (visor de reporte histórico de la TUI).
#[derive(Debug, Clone, Default)]
pub struct AuditSummary {
    pub total_records: usize,
    pub burst_completed_count: usize,
    pub rollback_count: usize,
    pub total_pnl: Decimal,
    pub recent_records: Vec<AuditRecord>,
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

    /// Carga y calcula las métricas consolidadas leyendo audit_log.jsonl
    pub fn load_audit_summary(&self) -> AuditSummary {
        let path = &self.audit_file_path;
        if !path.exists() {
            return AuditSummary::default();
        }

        let mut summary = AuditSummary::default();
        if let Ok(content) = std::fs::read_to_string(path) {
            let mut all_records = Vec::new();
            for line in content.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(record) = serde_json::from_str::<AuditRecord>(line) {
                    summary.total_records += 1;
                    match record.event_type {
                        AuditEventType::BurstCompleted => {
                            summary.burst_completed_count += 1;
                            summary.total_pnl += record.profit_loss;
                        }
                        AuditEventType::EmergencyRollback => {
                            summary.rollback_count += 1;
                            summary.total_pnl += record.profit_loss;
                        }
                        _ => {}
                    }
                    all_records.push(record);
                }
            }
            summary.recent_records = all_records.into_iter().rev().take(6).collect();
        }
        summary
    }

    /// Obtiene el timestamp actual en milisegundos Unix (fuente única: `common::time`)
    pub fn get_timestamp_ms() -> u64 {
        common::time::now_ms()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PASO 2: los registros ANTIGUOS de audit_log.jsonl no llevan los campos
    /// reales del fill (PASO 2) — deben seguir parseando (None por default).
    #[test]
    fn parses_legacy_order_audit_without_fill_fields() {
        let legacy = r#"{
            "leg": 1,
            "symbol": "BTCUSDT",
            "side": "BUY",
            "order_type": "MARKET",
            "quantity": "0.00011",
            "order_id": 123,
            "status": "FILLED",
            "error_message": null
        }"#;
        let audit: OrderAudit = serde_json::from_str(legacy).unwrap();
        assert_eq!(audit.status, "FILLED");
        assert!(audit.executed_qty.is_none());
        assert!(audit.avg_fill_price.is_none());
        assert!(audit.commission.is_none());
        assert!(audit.commission_asset.is_none());
        assert!(audit.filled_at_ms.is_none());
    }

    /// PASO 2: los campos reales del fill deben serializarse y volver a leerse.
    #[test]
    fn roundtrips_new_fill_fields() {
        let audit = OrderAudit {
            leg: 1,
            symbol: "BTCUSDT".into(),
            side: "BUY".into(),
            order_type: "MARKET".into(),
            quantity: "0.00011".into(),
            order_id: Some(123),
            status: "FILLED".into(),
            error_message: None,
            executed_qty: Some("0.00011".into()),
            avg_fill_price: Some("120000.12".into()),
            commission: Some("0.000000011".into()),
            commission_asset: Some("BTC".into()),
            filled_at_ms: Some(1_760_000_000_000),
        };
        let json = serde_json::to_string(&audit).unwrap();
        let back: OrderAudit = serde_json::from_str(&json).unwrap();
        assert_eq!(back.executed_qty.as_deref(), Some("0.00011"));
        assert_eq!(back.commission_asset.as_deref(), Some("BTC"));
        assert_eq!(back.filled_at_ms, Some(1_760_000_000_000));
    }
}
