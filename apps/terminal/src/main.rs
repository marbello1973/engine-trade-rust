mod app;
mod event;
mod telegram;
mod tui;
mod ui;

use common::traits::Initializable;
use config::Config;
use engine::startup::{EngineInstance, create_engine_from_config};
use exchange::{BinanceWebSocketClient, OrderBookTicker};
use logger::Logger;
use risk::Risk;
use std::time::Duration;
use storage::Storage;
use strategy::strategy::Strategy;
use tokio::sync::mpsc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Inicializar configuración y sistema de logs
    let mut config = Config::new();
    config.initialize()?;

    let mut logger = Logger::new();
    logger.initialize()?;

    let storage = Storage::new();
    let strategy = Strategy::default();
    let risk = Risk::default();

    // 2. Crear e inicializar el motor según el entorno (.env)
    let mut engine_instance =
        create_engine_from_config(config.clone(), logger, storage, strategy, risk)?;

    match &mut engine_instance {
        EngineInstance::Testnet(engine) => {
            engine.initialize()?;
            engine.run()?;
            tracing::info!("Motor iniciado en ENTORNO TESTNET (Binance)");
        }
        EngineInstance::Mock(engine) => {
            engine.initialize()?;
            engine.run()?;
            tracing::info!("Motor iniciado en ENTORNO MOCK (Simulación)");
        }
    }

    // 3. Crear canal MPSC (capacidad de 100 tickers)
    let (tx, rx) = mpsc::channel::<OrderBookTicker>(100);

    // 4. Lanzar cliente WebSocket en segundo plano con Reconexión Automática y Exponential Backoff
    if config
        .trading
        .environment
        .to_lowercase()
        .contains("testnet")
        || config.trading.environment.to_lowercase().contains("live")
    {
        let base_ws = config
            .binance
            .ws_url
            .trim_end_matches('/')
            .trim_end_matches("/ws");

        let ws_url = format!(
            "{}/stream?streams=btcusdt@bookTicker/ethbtc@bookTicker/ethusdt@bookTicker",
            base_ws
        );

        let tx_clone = tx.clone();
        tokio::spawn(async move {
            let mut backoff_secs = 1u64;
            let max_backoff_secs = 32u64;

            loop {
                let ws_client = BinanceWebSocketClient::new(ws_url.clone());
                tracing::info!("🔌 Iniciando conexión WebSocket con Binance...");

                let start_time = std::time::Instant::now();
                let result = ws_client.listen_book_tickers(tx_clone.clone()).await;

                // Si la conexión se mantuvo estable por más de 30 segundos, resetear el backoff a 1s
                if start_time.elapsed() > Duration::from_secs(30) {
                    backoff_secs = 1;
                }

                match result {
                    Ok(_) => {
                        tracing::warn!(
                            "⚠️ Conexión WebSocket cerrada por el servidor. Reintentando..."
                        );
                    }
                    Err(e) => {
                        tracing::error!(
                            "❌ Error en WebSocket de Binance: {:?}. Reintentando...",
                            e
                        );
                    }
                }

                tracing::info!(
                    "⏳ Esperando {}s antes de reconectar (Exponential Backoff)...",
                    backoff_secs
                );
                tokio::time::sleep(Duration::from_secs(backoff_secs)).await;

                // Escalado exponencial del intervalo (1s -> 2s -> 4s -> 8s -> 16s -> 32s)
                backoff_secs = std::cmp::min(backoff_secs * 2, max_backoff_secs);
            }
        });
    }

    // 5. Inicializar la TUI pasándole la instancia real del motor (Testnet o Mock)
    let mut app = app::App::new(engine_instance, config.trading.environment.clone())?;
    let mut terminal = tui::init()?;

    // 6. Ejecutar el bucle de la TUI recibiendo los tickers por `rx`
    let res = app.run(&mut terminal, rx).await;

    // 7. Restaurar el estado de la terminal al salir
    tui::restore()?;

    if let Err(err) = res {
        println!("Error ejecutando TUI: {:?}", err);
    }
    Ok(())
}
