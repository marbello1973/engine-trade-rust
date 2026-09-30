mod app;
mod event;
mod tui;
mod ui;

use common::traits::Initializable;
use config::Config;
use engine::startup::{EngineInstance, create_engine_from_config};
use exchange::{BinanceWebSocketClient, OrderBookTicker};
use logger::Logger;
use risk::Risk;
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

    // 4. Si estamos en Testnet, lanzar el cliente WebSocket en segundo plano
    if config
        .trading
        .environment
        .to_lowercase()
        .contains("testnet")
    {
        let base_ws_url = config
            .binance
            .ws_url
            .trim_end_matches('/')
            .trim_end_matches("/ws");

        let ws_url = format!(
            "{}/stream?streams=btcusdt@bookTicker/ethbtc@bookTicker/ethusdt@bookTicker",
            base_ws_url
        );

        let ws_client = BinanceWebSocketClient::new(ws_url);

        tokio::spawn(async move {
            if let Err(e) = ws_client.listen_book_tickers(tx).await {
                tracing::error!("Error en la conexión WebSocket de Binance: {:?}", e);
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
