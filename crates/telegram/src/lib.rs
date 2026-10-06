use reqwest::Client as HttpClient;
use serde::Serialize;
use std::error::Error;

/// Notificador asíncrono no bloqueante para enviar alertas en tiempo real a Telegram (@Binance_engine_bot)
#[derive(Debug, Clone)]
pub struct TelegramNotifier {
    pub bot_token: String,
    pub chat_id: String,
    pub enabled: bool,
    http_client: HttpClient,
}

#[derive(Serialize)]
struct TelegramSendMessagePayload<'a> {
    chat_id: &'a str,
    text: &'a str,
    parse_mode: &'a str,
    disable_web_page_preview: bool,
}

impl TelegramNotifier {
    pub fn new(bot_token: String, chat_id: String, enabled: bool) -> Self {
        Self {
            bot_token,
            chat_id,
            enabled,
            http_client: HttpClient::new(),
        }
    }

    /// Inicializa las credenciales leídas desde variables de entorno .env
    /// (`TELEGRAM_BOT_TOKEN`, `TELEGRAM_CHAT_ID`, `TELEGRAM_ENABLED`).
    /// Sin token/chat_id el notificador queda inerte (envíos no-op): nunca se
    /// manda a un chat por defecto hardcodeado (antes causaba "chat not found").
    pub fn from_env() -> Self {
        let bot_token = std::env::var("TELEGRAM_BOT_TOKEN").unwrap_or_default();
        let chat_id = std::env::var("TELEGRAM_CHAT_ID").unwrap_or_default();
        let enabled = std::env::var("TELEGRAM_ENABLED")
            .map(|v| v.to_lowercase() == "true" || v == "1")
            .unwrap_or(true);

        Self::new(bot_token, chat_id, enabled)
    }

    /// Envía un mensaje con formato HTML a Telegram API
    pub async fn send_message(&self, text: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        if !self.enabled || self.bot_token.is_empty() || self.chat_id.is_empty() {
            return Ok(());
        }

        let url = format!("https://api.telegram.org/bot{}/sendMessage", self.bot_token);
        let payload = TelegramSendMessagePayload {
            chat_id: &self.chat_id,
            text,
            parse_mode: "HTML",
            disable_web_page_preview: true,
        };

        let response = self.http_client.post(&url).json(&payload).send().await?;

        if !response.status().is_success() {
            let err_body = response.text().await?;
            return Err(format!("Telegram API Error: {}", err_body).into());
        }

        Ok(())
    }

    /// Spawnea una tarea no bloqueante en Tokio para enviar la alerta sin pausar el hilo TUI
    pub fn send_async(&self, message: String) {
        if !self.enabled || self.bot_token.is_empty() || self.chat_id.is_empty() {
            return;
        }

        let notifier = self.clone();
        tokio::spawn(async move {
            if let Err(e) = notifier.send_message(&message).await {
                tracing::error!("❌ Error enviando notificación Telegram: {:?}", e);
            }
        });
    }

    /// Alerta: Ráfaga completada exitosamente
    pub fn notify_burst_completed(
        &self,
        env: &str,
        path: &str,
        pnl_usdt: &str,
        current_cap: &str,
        trigger: &str,
    ) {
        let text = format!(
            "🚀 <b>¡RÁFAGA DE ARBITRAJE EJECUTADA!</b>\n\n            <b>Entorno:</b> <code>{}</code>\n            <b>Ruta:</b> <code>{}</code>\n            <b>Disparo:</b> <code>{}</code>\n            <b>PnL Operación:</b> <code>{} USDT</code>\n            <b>Capital Actual:</b> <code>{} USDT</code>\n\n            🤖 <i>@Binance_engine_bot • Engine Trade Rust</i>",
            env.to_uppercase(),
            path,
            trigger,
            pnl_usdt,
            current_cap
        );
        self.send_async(text);
    }

    /// Alerta: Activación de Circuit Breaker
    pub fn notify_circuit_breaker(&self, drawdown_pct: &str, current_cap: &str) {
        let text = format!(
            "🛑 <b>¡CIRCUIT BREAKER ACTIVADO!</b>\n\n            <b>Pérdida Acumulada:</b> <code>{}%</code>\n            <b>Capital Actual:</b> <code>{} USDT</code>\n            <b>Estado:</b> Motor PAUSADO automáticamente por gestión de riesgo.\n\n            ⚠️ <i>Usa 'R' en la terminal para reactivar el motor.</i>",
            drawdown_pct, current_cap
        );
        self.send_async(text);
    }

    /// Alerta: Emergency Rollback
    pub fn notify_rollback(&self, leg: u8, reason: &str, current_cap: &str) {
        let text = format!(
            "🚨 <b>¡EMERGENCY ROLLBACK EJECUTADO!</b>\n\n            <b>Pata Fallida:</b> <code>Pata {}</code>\n            <b>Motivo:</b> <code>{}</code>\n            <b>Capital Actual:</b> <code>{} USDT</code>\n\n            🛡️ <i>Posición reestructurada automáticamente a USDT.</i>",
            leg, reason, current_cap
        );
        self.send_async(text);
    }

    /// Alerta: Inicio de Sesión
    pub fn notify_startup(&self, env: &str, capital: &str) {
        let text = format!(
            "🟢 <b>MOTOR TRADE RUST INICIADO</b>\n\n            <b>Entorno:</b> <code>{}</code>\n            <b>Capital Inicial:</b> <code>{} USDT</code>\n            <b>Estado:</b> Escuchando WebSocket en tiempo real.\n\n            📲 <i>Notificaciones activas en @Binance_engine_bot</i>",
            env.to_uppercase(),
            capital
        );
        self.send_async(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prueba manual de extremo a extremo: lee `TELEGRAM_*` del .env y envía un
    /// mensaje real. Ignorada por defecto (usa la red); se lanza con:
    /// `cargo test -p telegram -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn send_test_message() {
        // cargo ejecuta el test con CWD en crates/telegram: apuntamos al .env de la raíz
        let _ = dotenvy::from_path(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env"));
        let notifier = TelegramNotifier::from_env();

        assert!(
            notifier.enabled && !notifier.bot_token.is_empty() && !notifier.chat_id.is_empty(),
            "falta config en .env: TELEGRAM_ENABLED/BOT_TOKEN/CHAT_ID"
        );

        notifier
            .send_message(
                "✅ <b>Prueba OK</b>: Telegram operativo desde <code>engine-trade-rust</code>.\nSi ves este mensaje, las alertas del bot están conectadas.",
            )
            .await
            .expect("fallo enviando el mensaje de prueba");
        println!(
            "✅ Mensaje de prueba enviado al chat_id={}",
            notifier.chat_id
        );
    }
}
