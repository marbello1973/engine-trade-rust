use crate::binance::dto::BinanceStreamWrapper;
use crate::exchange::OrderBookTicker;
use futures_util::StreamExt;
use models::{Price, Quantity, Symbol};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message};
use tracing::{error, info, warn};

/// Límite de silencio aceptable en el stream (§Etapa 4: diagnóstico de la
/// conexión half-open del 2026-10-05). Con 725 streams activos los mensajes
/// llegan cada milisegundos: 30 s sin UN solo frame significa que la conexión
/// está muerta por la red/servidor pero el socket local sigue "ESTABLISHED"
/// (recv() no devuelve error nunca → el loop de reconexión no se enteraba y
/// el bot quedaba CIEGO de forma indefinida). Al expirar se devuelve `Err`
/// y `spawn_ws_reconnect_loop` (main.rs) reconecta con backoff.
const WS_IDLE_TIMEOUT_SECS: u64 = 30;

pub struct BinanceWebSocketClient {
    ws_url: String,
    /// Máximo silencio permitido antes de forzar la reconexión.
    idle_timeout: Duration,
}

impl BinanceWebSocketClient {
    pub fn new(ws_url: String) -> Self {
        Self {
            ws_url,
            idle_timeout: Duration::from_secs(WS_IDLE_TIMEOUT_SECS),
        }
    }

    /// Sustituye el límite de silencio (para tests herméticos con un servidor
    /// local mudo, sin esperar 30 s reales).
    pub fn with_idle_timeout(mut self, max_idle: Duration) -> Self {
        self.idle_timeout = max_idle;
        self
    }

    ///Se conecta a la URL de Binance WS y transmite cada OrderBookTicker procesado
    ///a través del canal asíncrono `tx`.
    pub async fn listen_book_tickers(
        &self,
        tx: mpsc::Sender<OrderBookTicker>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        info!("Conectando al WebSocket de Binance: {}", self.ws_url);
        let (ws_stream, _) = connect_async(&self.ws_url).await?;
        let (_, mut read) = ws_stream.split();

        // Contadores de salud del stream (diagnóstico de pérdidas silenciosas)
        let mut recibidos = 0u64;
        let mut parse_ok = 0u64;
        let mut enviados = 0u64;
        let mut descartados = 0u64;

        loop {
            // Cualquier frame (datos, Ping/Pong) prueba que la conexión está
            // viva y reinicia el cronómetro; si NO llega nada en el límite,
            // la conexión está muda → error → reconexión (nunca se queda
            // esperando para siempre en una conexión half-open).
            let next = tokio::time::timeout(self.idle_timeout, read.next()).await;
            let message_result = match next {
                Ok(Some(message)) => message,
                Ok(None) => {
                    // El stream terminó sin frame de Close: también reconectar.
                    warn!("Stream WebSocket finalizado sin Close.");
                    break;
                }
                Err(_) => {
                    error!(
                        "Sin datos del WebSocket durante {}s (conexión half-open/muda) \
                         — devolviendo error para forzar la reconexión.",
                        self.idle_timeout.as_secs()
                    );
                    return Err(format!(
                        "WS idle: sin datos durante {}s (conexión muda) — forzando reconexión",
                        self.idle_timeout.as_secs()
                    )
                    .into());
                }
            };
            match message_result {
                Ok(Message::Text(text)) => {
                    recibidos += 1;
                    // Deserializar mensaje JSON
                    if let Ok(wrapper) = serde_json::from_str::<BinanceStreamWrapper>(&text) {
                        parse_ok += 1;
                        // Convertir los DTOs en objetos de Dominio validados
                        if let (
                            Ok(symbol),
                            Ok(bid_price),
                            Ok(bid_quantity),
                            Ok(ask_price),
                            Ok(ask_quantity),
                        ) = (
                            Symbol::new(&wrapper.data.symbol),
                            Price::new(wrapper.data.bid_price),
                            Quantity::new(wrapper.data.bid_qty),
                            Price::new(wrapper.data.ask_price),
                            Quantity::new(wrapper.data.ask_qty),
                        ) {
                            let ticker = OrderBookTicker {
                                symbol,
                                bid_price,
                                bid_quantity,
                                ask_price,
                                ask_quantity,
                            };

                            // Enviar el ticker hacia el motor a través del canal
                            if let Err(e) = tx.send(ticker).await {
                                warn!("El canal de transmisión se ha cerrado: {:?}", e);
                                break;
                            }
                            enviados += 1;
                        } else {
                            descartados += 1;
                            if descartados <= 3 {
                                warn!("Validación fallida: {:?}", wrapper.data);
                            }
                        }
                    } else {
                        descartados += 1;
                        if descartados <= 3 {
                            warn!("JSON no parseable: {}", &text[..text.len().min(160)]);
                        }
                    }

                    if recibidos % 500 == 0 {
                        info!(
                            "WS stats: recibidos={} parse_ok={} enviados={} descartados={}",
                            recibidos, parse_ok, enviados, descartados
                        );
                    }
                }
                Ok(Message::Ping(_)) => {
                    // El keep-alive PONG es gestionado automáticamente por tungstenite
                }
                Ok(Message::Close(_)) => {
                    warn!("Servidor cerró la conexión WebSocket.");
                    break;
                }
                Err(e) => {
                    error!("Error leyendo del WebSocket: {:?}", e);
                    break;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::SinkExt;
    use tokio::net::TcpListener;

    /// Servidor WS local que completa el handshake y después queda MUDO
    /// (simula una conexión half-open: socket estable, cero datos — el
    /// incidente real del 2026-10-05).
    async fn silent_ws_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            if let Ok(ws) = tokio_tungstenite::accept_async(stream).await {
                // Conexión abierta y sin enviar NADA durante 15 s.
                tokio::time::sleep(Duration::from_secs(15)).await;
                drop(ws);
            }
        });
        format!("ws://{}", addr)
    }

    /// Servidor WS local que emite bookTickers válidos cada 100 ms y cierra
    /// con `Close` al terminar (para probar que NO hay falso timeout).
    async fn chatty_ws_server(n: u32) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            if let Ok(ws) = tokio_tungstenite::accept_async(stream).await {
                let (mut write, _read) = ws.split();
                for i in 0..n {
                    let msg = format!(
                        r#"{{"stream":"btcusdt@bookTicker","data":{{"u":{},"s":"BTCUSDT","b":"60000","B":"1","a":"60001","A":"1"}}}}"#,
                        i
                    );
                    if write.send(Message::Text(msg.into())).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                let _ = write.send(Message::Close(None)).await;
            }
        });
        format!("ws://{}", addr)
    }

    /// Regresión directa del incidente 2026-10-05: con una conexión muda el
    /// cliente NO debe quedarse esperando para siempre en `recv()` — debe
    /// devolver el error que dispara la reconexión, en menos de 1 s.
    #[tokio::test]
    async fn conexion_muda_devuelve_error_en_vez_de_colgarse() {
        let url = silent_ws_server().await;
        let client = BinanceWebSocketClient::new(url).with_idle_timeout(Duration::from_millis(300));
        let (tx, _rx) = mpsc::channel(8);
        let start = std::time::Instant::now();
        let err = client
            .listen_book_tickers(tx)
            .await
            .expect_err("una conexión muda debe fallar por idle");
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(3),
            "no debe colgarse: {elapsed:?}"
        );
        assert!(err.to_string().contains("sin datos"), "{err}");
    }

    /// Con datos fluyendo (100 ms entre frames < timeout de 300 ms) NO hay
    /// falso positivo: los N tickers llegan al canal y el `Close` del
    /// servidor termina el bucle con `Ok`.
    #[tokio::test]
    async fn datos_fluidos_no_disparan_el_timeout() {
        let url = chatty_ws_server(8).await;
        let client = BinanceWebSocketClient::new(url).with_idle_timeout(Duration::from_millis(300));
        let (tx, mut rx) = mpsc::channel(16);
        client
            .listen_book_tickers(tx)
            .await
            .expect("con datos y Close el bucle debe terminar bien");
        let mut recibidos = 0;
        while rx.try_recv().is_ok() {
            recibidos += 1;
        }
        assert_eq!(recibidos, 8, "los 8 bookTickers deben llegar al canal");
    }
}
