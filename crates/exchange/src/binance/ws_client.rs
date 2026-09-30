use crate::binance::dto::BinanceStreamWrapper;
use crate::exchange::OrderBookTicker;
use futures_util::StreamExt;
use models::{Price, Quantity, Symbol};
use tokio::sync::mpsc;
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message};
use tracing::{error, info, warn};

pub struct BinanceWebSocketClient {
    ws_url: String,
}

impl BinanceWebSocketClient {
    pub fn new(ws_url: String) -> Self {
        Self { ws_url }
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

        while let Some(message_result) = read.next().await {
            match message_result {
                Ok(Message::Text(text)) => {
                    // Deserializar mensaje JSON
                    if let Ok(wrapper) = serde_json::from_str::<BinanceStreamWrapper>(&text) {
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
                        }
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
