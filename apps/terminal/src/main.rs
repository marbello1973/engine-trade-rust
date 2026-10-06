mod app;
mod tui;
mod ui;

use common::traits::Initializable;
use config::Config;
use engine::startup::{EngineInstance, create_engine_from_config};
use exchange::{BinanceRestClient, BinanceWebSocketClient, OrderBookTicker};
use logger::Logger;
use std::time::Duration;
use storage::Storage;
use strategy::strategy::{Strategy, StrategyConfig};
use tokio::sync::mpsc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Inicializar configuración y sistema de logs
    let mut config = Config::new();
    config.initialize()?;

    let mut logger = Logger::new();
    logger.initialize()?;

    let storage = Storage::new();
    // La estrategia recibe sus parámetros del .env (TRADING_MIN_PROFIT_THRESHOLD
    // y TRADING_TAKER_FEE_RATE); antes usaba Strategy::default() y los ignoraba.
    let strategy = Strategy::new(StrategyConfig {
        min_profit_threshold: config.trading.min_profit_threshold,
        taker_fee_rate: config.trading.taker_fee_rate,
    });

    // 2. Crear e inicializar el motor según el entorno (.env)
    // (el RiskManager ya no va al motor: lo posee la App y lo inyecta en cada tick)
    let mut engine_instance = create_engine_from_config(config.clone(), logger, storage, strategy)?;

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
    // Nº real de streams suscritos (para el panel de diagnóstico; 0 en modo Mock).
    let mut ws_streams_suscritos: usize = 0;
    if config::environment::uses_real_api(&config.trading.environment) {
        let base_ws = config
            .binance
            .ws_url
            .trim_end_matches('/')
            .trim_end_matches("/ws");

        // SEGUNDA ETAPA §2/§6: exchangeInfo completo → descubrimiento de
        // triángulos → streams de los triángulos soportados (+ los 3
        // canónicos), reutilizando el MISMO cliente y loop de reconexión.
        let symbols = discover_ws_symbols(&config).await;
        ws_streams_suscritos = symbols.len();

        // Límite de streams combinados por conexión de Binance: 1024.
        const MAX_STREAMS_POR_CONEXION: usize = 1024;
        let total_conexiones = symbols.len().div_ceil(MAX_STREAMS_POR_CONEXION).max(1);
        if total_conexiones > 1 {
            tracing::info!(
                "🔁 {} streams → {} conexiones WS (límite de 1024 streams/conexión)",
                symbols.len(),
                total_conexiones
            );
        }

        for chunk in symbols.chunks(MAX_STREAMS_POR_CONEXION) {
            let ws_url = format!(
                "{}/stream?streams={}",
                base_ws,
                chunk
                    .iter()
                    .map(|s| format!("{}@bookTicker", s.to_lowercase()))
                    .collect::<Vec<_>>()
                    .join("/")
            );
            spawn_ws_reconnect_loop(ws_url, tx.clone());
        }
    }

    // 5. Inicializar la TUI pasándole la instancia real del motor (Testnet o Mock)
    let mut app = app::App::new(engine_instance, config.trading.environment.clone())?;
    app.ws_subscribed_streams = ws_streams_suscritos;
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

/// SEGUNDA ETAPA §2/§6: símbolos a los que suscribirse en el bookTicker.
///
/// - Descarga exchangeInfo **completo** con el cliente REST existente y
///   descubre los triángulos (`domain::discovery`).
/// - Se suscriben los triángulos **soportados**; los `UNSUPPORTED_DIRECTION`
///   se rechazan por dirección sin necesitar tickers (§4/§14).
/// - Se añaden SIEMPRE los 3 símbolos canónicos: la ráfaga en vivo no puede
///   quedarse sin datos aunque el descubrimiento no encuentre nada.
/// - Si exchangeInfo falla → comportamiento anterior (solo canónicos).
async fn discover_ws_symbols(config: &Config) -> Vec<String> {
    let canonical = [domain::path::LEG1, domain::path::LEG2, domain::path::LEG3];

    let client = BinanceRestClient::new(
        config.binance.api_key.clone(),
        config.binance.secret_key.clone(),
        config.binance.rest_url.clone(),
    );

    match client.fetch_exchange_info().await {
        Ok(infos) => {
            use domain::discovery::DirectionStatus;
            let markets: Vec<_> = infos.iter().map(|s| s.to_market_info()).collect();
            let candidates =
                domain::discovery::discover_triangles(&markets, domain::discovery::QUOTE_ASSET);
            let soportados = candidates
                .iter()
                .filter(|c| c.status == DirectionStatus::Supported)
                .count();

            let mut set: std::collections::BTreeSet<String> =
                canonical.iter().map(|s| s.to_string()).collect();
            for c in candidates
                .iter()
                .filter(|c| c.status == DirectionStatus::Supported)
            {
                set.insert(c.symbol_leg1.clone());
                set.insert(c.symbol_leg2.clone());
                set.insert(c.symbol_leg3.clone());
            }

            tracing::info!(
                "🔭 exchangeInfo: {} símbolos | triángulos descubiertos: {} ({} soportados) → {} streams WS",
                infos.len(),
                candidates.len(),
                soportados,
                set.len()
            );
            set.into_iter().collect()
        }
        Err(e) => {
            tracing::warn!(
                "⚠️ exchangeInfo falló ({:?}); suscripción WS solo con los canónicos: {:?}",
                e,
                canonical
            );
            canonical.iter().map(|s| s.to_string()).collect()
        }
    }
}

/// Loop de reconexión WebSocket con Exponential Backoff (1s → 32s).
/// Extraído sin cambiar la lógica para poder lanzar una conexión por chunk
/// de streams (Binance admite hasta 1024 streams combinados por conexión).
fn spawn_ws_reconnect_loop(ws_url: String, tx: mpsc::Sender<OrderBookTicker>) {
    tokio::spawn(async move {
        let mut backoff_secs = 1u64;
        let max_backoff_secs = 32u64;

        loop {
            let ws_client = BinanceWebSocketClient::new(ws_url.clone());
            tracing::info!("🔌 Iniciando conexión WebSocket con Binance...");

            let start_time = std::time::Instant::now();
            let result = ws_client.listen_book_tickers(tx.clone()).await;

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
                    tracing::error!("❌ Error en WebSocket de Binance: {:?}. Reintentando...", e);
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
