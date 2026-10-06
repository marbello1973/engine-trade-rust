use std::time::{SystemTime, UNIX_EPOCH};

/// Marca de tiempo actual en milisegundos Unix.
/// Única fuente de verdad para timestamps en milisegundos (auditoría, riesgo, REST).
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Marca de tiempo actual en segundos Unix.
/// Única fuente de verdad para timestamps en segundos (registros históricos).
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
