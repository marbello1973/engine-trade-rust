/// Carga una credencial cifrada con systemd-creds (`~/.config/keys/binance_*.cred`).
///
/// Devuelve `None` si el archivo no existe, `systemd-creds` falla o el resultado
/// está vacío; el llamador (TUI) cae entonces a las claves del `.env`.
///
/// El decrypt falla de forma **intermitente** (`Failed to decrypt:
/// io.systemd.System`, a veces tras ~25s): por eso se reintenta (3 intentos) y
/// cada fallo se deja trazado en el log — sin claves, el cliente REST firmado
/// degrada a `-2014 API-key format invalid` en Binance.
///
/// Nota: puede tardar varios segundos (subprocess síncrono) o bloquear fuera de
/// una sesión systemd completa — comportamiento heredado, no cambiar sin revisarlo.
pub fn load_systemd_credential(path: &str) -> Option<String> {
    let expanded = if path.starts_with("~/") {
        if let Ok(home) = std::env::var("HOME") {
            path.replacen("~", &home, 1)
        } else {
            path.to_string()
        }
    } else {
        path.to_string()
    };

    if !std::path::Path::new(&expanded).exists() {
        return None;
    }

    const MAX_INTENTOS: u8 = 3;
    for intento in 1..=MAX_INTENTOS {
        let resultado = std::process::Command::new("systemd-creds")
            .args(["decrypt", &expanded])
            .output();

        match resultado {
            Ok(output) if output.status.success() => {
                let cred = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !cred.is_empty() {
                    if intento > 1 {
                        tracing::info!(
                            "systemd-creds: decrypt '{}' correcto en el intento {}/{}",
                            expanded,
                            intento,
                            MAX_INTENTOS
                        );
                    }
                    return Some(cred);
                }
                tracing::warn!(
                    "systemd-creds: decrypt '{}' sin salida (intento {}/{})",
                    expanded,
                    intento,
                    MAX_INTENTOS
                );
            }
            Ok(output) => tracing::warn!(
                "systemd-creds: decrypt '{}' falló (intento {}/{}): {} — {}",
                expanded,
                intento,
                MAX_INTENTOS,
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            Err(e) => {
                tracing::warn!(
                    "systemd-creds: no se pudo ejecutar decrypt '{}': {:?}",
                    expanded,
                    e
                );
                break; // sin binario no hay nada que reintentar
            }
        }

        if intento < MAX_INTENTOS {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }

    tracing::error!(
        "systemd-creds: decrypt '{}' agotó los {} intentos — se usará el fallback del .env",
        expanded,
        MAX_INTENTOS
    );
    None
}
