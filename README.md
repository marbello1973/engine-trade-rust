# Trading Engine

Este repositorio contiene la implementación del **Trading Engine** en Rust, estructurado como un espacio de trabajo (*workspace*) modular que separa la aplicación de terminal, los módulos principales del motor, los modelos de dominio, las configuraciones y los servicios auxiliares.

-----

## Estructura del Proyecto

``` text
engine-trade-rust/
├── Cargo.toml
├── Cargo.lock
├── apps/
│   └── terminal/
│       ├── Cargo.toml
│       └── src/
│           └── main.rs
└── crates/
    ├── common/
    │   ├── Cargo.toml
    │   └── src/
    │       ├── error.rs
    │       ├── lib.rs
    │       ├── traits.rs
    │       └── version.rs
    ├── config/
    │   ├── Cargo.toml
    │   └── src/
    │       ├── app.rs
    │       ├── binance.rs
    │       ├── config.rs
    │       ├── database.rs
    │       ├── lib.rs
    │       ├── logging.rs
    │       └── trading.rs
    ├── engine/
    │   ├── Cargo.toml
    │   └── src/
    │       ├── builder.rs
    │       ├── engine.rs
    │       ├── lib.rs
    │       ├── startup.rs
    │       └── state.rs
    ├── exchange/
    │   └── Cargo.toml
    ├── logger/
    │   ├── Cargo.toml
    │   └── src/
    │       ├── level.rs
    │       ├── lib.rs
    │       └── logger.rs
    ├── models/
    │   ├── Cargo.toml
    │   └── src/
    │       ├── environment.rs
    │       ├── lib.rs
    │       ├── order.rs
    │       ├── order_id.rs
    │       ├── order_side.rs
    │       ├── order_status.rs
    │       ├── price.rs
    │       ├── quantity.rs
    │       └── symbol.rs
    ├── risk/
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       └── risk.rs
    ├── storage/
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       └── storage.rs
    └── strategy/
        ├── Cargo.toml
        └── src/
            ├── lib.rs
            └── strategy.rs

```

-----

## Configuración del Workspace y Dependencias

### `/Cargo.toml`

``` toml
[workspace]
members = ["apps/terminal","crates/common", "crates/config", "crates/engine", "crates/exchange", "crates/logger", "crates/models", "crates/risk", "crates/storage", "crates/strategy"]

resolver = "2"

```

-----

## Código Fuente por Ubicación

### Aplicación Principal

#### `/apps/terminal/Cargo.toml`

``` toml
[package]
name = "terminal"
version = "0.1.0"
edition = "2024"

[dependencies]
engine = { path = "../../crates/engine/" }
config = { path = "../../crates/config/" }
logger = { path = "../../crates/logger/" }
storage = { path = "../../crates/storage/" }
common = { path = "../../crates/common/" }

```

#### `/apps/terminal/src/main.rs`

``` rust
use common::error::EngineError;
use engine::Engine;

fn main() -> Result<(), EngineError> {
 let mut engine = Engine::builder().build();
 engine.initialize()?;
 engine.run()?;
 println!("Estado actual: {:?}", engine.state());
 Ok(())
}

```

-----

### Crates Base (`/crates/`)

-----

#### 1\. Common (`/crates/common/`)

##### `/crates/common/Cargo.toml`

``` toml
[package]
name = "common"
version = "0.1.0"
edition = "2024"

[dependencies]

```

##### `/crates/common/src/lib.rs`

``` rust
//! Crate común para todo el proyecto Trading Engine.
pub mod error;
pub mod traits;
pub mod version;

```

##### `/crates/common/src/error.rs`

``` rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
 Unknown,
 InvalidSymbol,
 InvalidConfiguration,
 InvalidStateTransition,
 InvalidQuantity,
 InvalidPrice,
 InvalidState,
 Network,
 Storage,
}

```

##### `/crates/common/src/traits.rs`

``` rust
use crate::error::EngineError;

pub trait Initializable {
 fn initialize(&mut self) -> Result<(), EngineError>;
}

```

##### `/crates/common/src/version.rs`

``` rust
pub const APP_NAME: &str = "trading-engine";

```

-----

#### 2\. Configuración (`/crates/config/`)

##### `/crates/config/Cargo.toml`

``` toml
[package]
name = "config"
version = "0.1.0"
edition = "2024"

[dependencies]
common = { path = "../common"}

```

##### `/crates/config/src/lib.rs`

``` rust
pub mod app;
pub mod binance;
pub mod config;
pub mod database;
pub mod logging;
pub mod trading;

pub use config::Config;

```

##### `/crates/config/src/config.rs`

``` rust
use crate::{
 app::AppConfig, binance::BinanceConfig, database::DatabaseConfig, logging::LoggingConfig,
 trading::TradingConfig,
};

use common::traits::Initializable;

pub struct Config {
 pub app: AppConfig,
 pub binance: BinanceConfig,
 pub database: DatabaseConfig,
 pub logging: LoggingConfig,
 pub trading: TradingConfig,
}

impl Initializable for Config {
 fn initialize(&mut self) -> Result<(), common::error::EngineError> {
 println!("Config inicializado");
 Ok(())
 }
}

impl Config {
 pub fn new() -> Self {
 Self {
 app: AppConfig {},
 binance: BinanceConfig {},
 database: DatabaseConfig {},
 logging: LoggingConfig {},
 trading: TradingConfig {},
 }
 }
}

```

##### `/crates/config/src/app.rs`

``` rust
pub struct AppConfig;

```

##### `/crates/config/src/binance.rs`

``` rust
pub struct BinanceConfig;

```

##### `/crates/config/src/database.rs`

``` rust
pub struct DatabaseConfig;

```

##### `/crates/config/src/logging.rs`

``` rust
pub struct LoggingConfig;

```

##### `/crates/config/src/trading.rs`

``` rust
pub struct TradingConfig;

```

-----

#### 3\. Motor Principal (`/crates/engine/`)

##### `/crates/engine/Cargo.toml`

``` toml
[package]
name = "engine"
version = "0.1.0"
edition = "2024"

[dependencies]
common = { path = "../common" }
config = { path = "../config" }
logger = { path = "../logger" }
storage = { path = "../storage" }

```

##### `/crates/engine/src/lib.rs`

``` rust
//!Motor principal del Trading Engine

pub mod builder;
pub mod engine;
pub mod startup;
pub mod state;

pub use builder::EngineBuilder;
pub use engine::Engine;
pub use state::EngineState;

```

##### `/crates/engine/src/engine.rs`

``` rust
//! Motor principal del sistema
use crate::EngineBuilder;
use crate::EngineState;
use common::{error::EngineError, traits::Initializable};
use config::Config;
use logger::Logger;
use storage::Storage;

pub struct Engine {
 state: EngineState,
 config: Config,
 logger: Logger,
 storage: Storage,
}

impl Engine {
 /// Crea una nueva instancia del motor
 pub fn new(config: Config, logger: Logger, storage: Storage) -> Self {
 Self {
 state: EngineState::Created,
 config,
 logger,
 storage,
 }
 }

 pub fn run(&mut self) -> Result<(), EngineError> {
 match self.state {
 EngineState::Ready => {
 self.state = EngineState::Running;
 println!("Trading Engine iniciado.");
 }
 _ => {
 println!(
 "No es posible iniciar motor desde el estado {:?}...",
 self.state
 );
 }
 }
 Ok(())
 }

 pub fn initialize(&mut self) -> Result<(), EngineError> {
 self.state = EngineState::Initializing;
 self.logger.initialize()?;
 self.storage.initialize()?;
 self.config.initialize()?;
 self.state = EngineState::Ready;
 Ok(())
 }

 pub fn state(&self) -> EngineState {
 self.state
 }

 pub fn builder() -> EngineBuilder {
 EngineBuilder::new()
 }
}

/// Tests
#[cfg(test)]
mod tests {
 use super::*;
 use common::error::EngineError;

 #[test]
 fn engine_starts_in_created_state() {
 let engine = Engine::new(
 config::Config::new(),
 logger::Logger::new(),
 storage::Storage::new(),
 );
 assert_eq!(engine.state(), EngineState::Created);
 }

 #[test]
 fn engine_changes_to_running() -> Result<(), EngineError> {
 let mut engine = Engine::new(
 config::Config::new(),
 logger::Logger::new(),
 storage::Storage::new(),
 );
 engine.initialize()?;
 engine.run()?;
 assert_eq!(engine.state(), EngineState::Running);
 Ok(())
 }
}

```

##### `/crates/engine/src/builder.rs`

``` rust
use config::Config;
use logger::Logger;
use storage::Storage;

use crate::Engine;

pub struct EngineBuilder;

impl EngineBuilder {
 pub fn new() -> Self {
 Self {}
 }
 pub fn build(self) -> Engine {
 Engine::new(Config::new(), Logger::new(), Storage::new())
 }
}

```

##### `/crates/engine/src/state.rs`

``` rust
//! Estados del Trading Engine.
/// Representa el estado actual del motor.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineState {
 /// El motor fue creado pero aún no inicia.
 Created,

 /// Inicializando componentes.
 Initializing,

 /// Todo listo para operar.
 Ready,

 /// Ejecutando el ciclo principal.
 Running,

 /// Pausado por el usuario.
 Paused,

 /// Cerrando recursos.
 Stopping,

 /// Detenido correctamente.
 Stopped,

 /// Error crítico.
 Failed,
}

```

##### `/crates/engine/src/startup.rs`

``` rust
//! Lógica de inicialización del Trading Engine.

```

-----

#### 4\. Modelos de Dominio (`/crates/models/`)

##### `/crates/models/Cargo.toml`

``` toml
[package]
name = "models"
version = "0.1.0"
edition = "2024"

[dependencies]
common = { path = "../../crates/common/" }

[dependencies.uuid]
version = "1.24.0"
features = [ "v4"]

```

##### `/crates/models/src/lib.rs`

``` rust
pub mod environment;
pub mod order;
pub mod order_id;
pub mod order_side;
pub mod order_status;
pub mod price;
pub mod quantity;
pub mod symbol;

pub use environment::Environment;
pub use order::Order;
pub use order_id::OrderId;
pub use order_status::OrderStatus;
pub use price::Price;
pub use quantity::Quantity;
pub use symbol::Symbol;

```

##### `/crates/models/src/order.rs`

``` rust
use common::error::EngineError;

use crate::{
 order_side::OrderSide, order_status::OrderStatus, price::Price, quantity::Quantity,
 symbol::Symbol,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Order {
 symbol: Symbol,
 price: Price,
 quantity: Quantity,
 side: OrderSide,
 status: OrderStatus,
}

impl Order {
 pub fn new(symbol: Symbol, price: Price, quantity: Quantity, side: OrderSide) -> Self {
 Self {
 symbol,
 price,
 quantity,
 side,
 status: OrderStatus::Created,
 }
 }

 pub fn symbol(&self) -> &Symbol {
 &self.symbol
 }

 pub fn price(&self) -> &Price {
 &self.price
 }

 pub fn quantity(&self) -> &Quantity {
 &self.quantity
 }

 pub fn side(&self) -> &OrderSide {
 &self.side
 }

 pub fn status(&self) -> &OrderStatus {
 &self.status
 }

 pub fn submit(&mut self) -> Result<(), EngineError> {
 match self.status {
 OrderStatus::Created => {
 self.status = OrderStatus::Submitted;
 Ok(())
 }
 _ => Err(EngineError::InvalidStateTransition),
 }
 }

 pub fn cancel(&mut self) -> Result<(), EngineError> {
 match self.status {
 OrderStatus::Created | OrderStatus::Submitted => {
 self.status = OrderStatus::Cancelled;
 Ok(())
 }
 _ => Err(EngineError::InvalidStateTransition),
 }
 }

 pub fn fill(&mut self) -> Result<(), EngineError> {
 match self.status {
 OrderStatus::Submitted => {
 self.status = OrderStatus::Filled;
 Ok(())
 }
 _ => Err(EngineError::InvalidStateTransition),
 }
 }
}

#[cfg(test)]
mod tests {
 use super::*;

 #[test]
 fn new_order_starts_in_created_status() {
 let order = Order::new(
 Symbol::new("BTCUSDT").unwrap(),
 Price::new(10.0).unwrap(),
 Quantity::new(1.0).unwrap(),
 OrderSide::Buy,
 );
 assert_eq!(order.status(), &OrderStatus::Created);
 }

 #[test]
 fn created_order_can_be_submitted() {
 let mut order = Order::new(
 Symbol::new("BTCUSDT").unwrap(),
 Price::new(10.0).unwrap(),
 Quantity::new(1.0).unwrap(),
 OrderSide::Buy,
 );
 assert!(order.submit().is_ok());
 assert_eq!(order.status(), &OrderStatus::Submitted);
 }

 #[test]
 fn created_order_can_be_cancelled() {
 let mut order = Order::new(
 Symbol::new("BTCUSDT").unwrap(),
 Price::new(10.0).unwrap(),
 Quantity::new(1.0).unwrap(),
 OrderSide::Buy,
 );
 assert!(order.cancel().is_ok());
 assert_eq!(order.status(), &OrderStatus::Cancelled);
 }

 #[test]
 fn submitted_order_can_be_cancelled() {
 let mut order = Order::new(
 Symbol::new("BTCUSDT").unwrap(),
 Price::new(10.0).unwrap(),
 Quantity::new(1.0).unwrap(),
 OrderSide::Buy,
 );
 assert!(order.submit().is_ok());
 assert!(order.cancel().is_ok());
 assert_eq!(order.status(), &OrderStatus::Cancelled);
 }

 #[test]
 fn submitted_order_can_be_filled() {
 let mut order = Order::new(
 Symbol::new("BTCUSDT").unwrap(),
 Price::new(10.0).unwrap(),
 Quantity::new(1.0).unwrap(),
 OrderSide::Buy,
 );
 order.submit().unwrap();
 order.fill().unwrap();
 assert_eq!(order.status(), &OrderStatus::Filled);
 }

 #[test]
 fn filled_order_cannot_be_submitted() {
 todo!()
 }
}

```

##### `/crates/models/src/order_id.rs`

``` rust
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderId {
 value: Uuid,
}

impl OrderId {
 pub fn new() -> Self {
 Self {
 value: Uuid::new_v4(),
 }
 }

 pub fn value(&self) -> &Uuid {
 &self.value
 }
}

```

##### `/crates/models/src/order_side.rs`

``` rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderSide {
 Buy,
 Sell,
}

impl OrderSide {
 pub fn opposite(&self) -> Self {
 match self {
 OrderSide::Buy => OrderSide::Sell,
 OrderSide::Sell => OrderSide::Buy,
 }
 }
}

#[cfg(test)]
mod tests {
 use super::*;

 #[test]
 fn creates_buy_side() {
 assert_eq!(OrderSide::Buy, OrderSide::Buy);
 }

 #[test]
 fn creates_sell_side() {
 assert_eq!(OrderSide::Sell, OrderSide::Sell);
 }

 #[test]
 fn buy_opposite_is_sell() {
 assert_eq!(OrderSide::Buy.opposite(), OrderSide::Sell);
 }

 #[test]
 fn sell_opposite_is_buy(){
 assert_eq!(OrderSide::Sell.opposite(), OrderSide::Buy);
 }
}

```

##### `/crates/models/src/order_status.rs`

``` rust
#[derive(Debug, Clone, PartialEq)]
pub enum OrderStatus {
 Created,
 Pending,
 Submitted,
 PartiallyFilled,
 Filled,
 Cancelled,
 Rejected,
 Expired,
}

impl OrderStatus {
 pub fn is_final(self) -> bool {
 matches!(
 self,
 Self::Filled | Self::Cancelled | Self::Rejected | Self::Expired
 )
 }
 pub fn is_active(self) -> bool {
 matches!(
 self,
 Self::Created | Self::Pending | Self::Submitted | Self::PartiallyFilled
 )
 }
 pub fn can_be_cancelled(self) -> bool {
 matches!(
 self,
 Self::Created | Self::Pending | Self::Submitted | Self::PartiallyFilled
 )
 }
}

#[cfg(test)]
mod tests {
 use super::*;

 #[test]
 fn filled_status_is_final() {
 assert!(OrderStatus::Filled.is_final());
 }

 #[test]
 fn created_status_is_not_final() {
 assert!(!OrderStatus::Created.is_final());
 }

 #[test]
 fn created_status_is_active() {
 assert!(OrderStatus::Created.is_active());
 }

 #[test]
 fn rejected_status_is_not_active() {
 assert!(!OrderStatus::Rejected.is_active());
 }

 #[test]
 fn pending_order_can_be_cancelled() {
 assert!(OrderStatus::Pending.can_be_cancelled());
 }
}

```

##### `/crates/models/src/price.rs`

``` rust
use common::error::EngineError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
 value: f64,
}

impl Price {
 pub fn new(value: f64) -> Result<Self, EngineError> {
 Self::validate(value)?;
 Ok(Self { value })
 }

 fn validate(value: f64) -> Result<(), EngineError> {
 if value.is_nan() {
 return Err(EngineError::InvalidPrice);
 }
 if value.is_infinite() {
 return Err(EngineError::InvalidPrice);
 }
 if value <= 0.0 {
 return Err(EngineError::InvalidPrice);
 }
 Ok(())
 }

 pub fn value(&self) -> f64 {
 self.value
 }
}

#[cfg(test)]
mod tests {
 use std::f64;

 use super::*;

 #[test]
 fn creates_valid_price() {
 assert!(Price::new(1.0).is_ok());
 }

 #[test]
 fn rejects_zero_price() {
 assert!(Price::new(0.0).is_err());
 }

 #[test]
 fn rejects_negative_price() {
 assert!(Price::new(-1.0).is_err());
 }

 #[test]
 fn rejects_infinite_price() {
 assert!(Price::new(f64::INFINITY).is_err());
 assert!(Price::new(f64::NEG_INFINITY).is_err());
 }

 #[test]
 fn rejects_nan_price() {
 assert!(Price::new(f64::NAN).is_err());
 }
}

```

##### `/crates/models/src/quantity.rs`

``` rust
use common::error::EngineError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quantity {
 value: f64,
}

impl Quantity {
 pub fn new(value: f64) -> Result<Self, EngineError> {
 Self::validate(value)?;
 Ok(Self { value })
 }

 fn validate(value: f64) -> Result<(), EngineError> {
 if value.is_nan() {
 return Err(EngineError::InvalidQuantity);
 }
 if value.is_infinite() {
 return Err(EngineError::InvalidQuantity);
 }
 if value <= 0.0 {
 return Err(EngineError::InvalidQuantity);
 }
 Ok(())
 }

 pub fn value(&self) -> f64 {
 self.value
 }
}

#[cfg(test)]
mod tests {
 use super::*;

 #[test]
 fn creates_valid_quantity() {
 assert!(Quantity::new(42.0).is_ok());
 }

 #[test]
 fn rejects_zero_quantity() {
 assert!(Quantity::new(0.0).is_err());
 }

 #[test]
 fn rejects_negative_quantity() {
 assert!(Quantity::new(-1.0).is_err());
 }

 #[test]
 fn rejects_infinite_quantity() {
 assert!(Quantity::new(f64::INFINITY).is_err());
 assert!(Quantity::new(f64::NEG_INFINITY).is_err());
 }

 #[test]
 fn rejects_nan_price() {
 assert!(Quantity::new(f64::NAN).is_err());
 }
}

```

##### `/crates/models/src/symbol.rs`

``` rust
use common::error::EngineError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
 value: String,
}

impl Symbol {
 pub fn new(value: impl Into<String>) -> Result<Self, EngineError> {
 let value = value.into();
 Self::validate(&value)?;
 Ok(Self { value })
 }

 fn validate(value: &str) -> Result<(), EngineError> {
 if value.is_empty() {
 return Err(EngineError::InvalidSymbol);
 }
 Ok(())
 }

 pub fn value(&self) -> &str {
 &self.value
 }
}

#[cfg(test)]
mod tests {
 use super::*;

 #[test]
 fn creates_symbol() {
 let symbol = Symbol::new("BTCUSDT").unwrap();
 assert_eq!(symbol.value(), "BTCUSDT");
 }

 #[test]
 fn rejects_empty_symbol() {
 let symbol = Symbol::new("");
 assert_eq!(symbol, Err(EngineError::InvalidSymbol));
 }
}

```

##### `/crates/models/src/environment.rs`

``` rust
pub struct Environment;

```

-----

#### 5\. Logger (`/crates/logger/`)

##### `/crates/logger/Cargo.toml`

``` toml
[package]
name = "logger"
version = "0.1.0"
edition = "2024"

[dependencies]
common = { path = "../common" }

```

##### `/crates/logger/src/lib.rs`

``` rust
pub mod level;
pub mod logger;

pub use logger::Logger;

```

##### `/crates/logger/src/logger.rs`

``` rust
use crate::level::LogLevel;
use common::{error::EngineError, traits::Initializable};

pub struct Logger {
 level: LogLevel,
}

impl Initializable for Logger {
 fn initialize(&mut self) -> Result<(), EngineError> {
 println!("Logger inicializado");
 Ok(())
 }
}

impl Logger {
 pub fn new() -> Self {
 Self {
 level: LogLevel::Info,
 }
 }

 pub fn level(&self) -> LogLevel {
 self.level
 }
}

```

##### `/crates/logger/src/level.rs`

``` rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
 Trace,
 Debug,
 Info,
 Warn,
 Error,
}

```

-----

#### 6\. Almacenamiento (`/crates/storage/`)

##### `/crates/storage/Cargo.toml`

``` toml
[package]
name = "storage"
version = "0.1.0"
edition = "2024"

[dependencies]
common = { path = "../common" }

```

##### `/crates/storage/src/lib.rs`

``` rust
mod storage;
pub use storage::Storage;

```

##### `/crates/storage/src/storage.rs`

``` rust
pub struct Storage;
use common::{error::EngineError, traits::Initializable};

impl Initializable for Storage {
 fn initialize(&mut self) -> Result<(), EngineError> {
 println!("Storage inicializado");
 Ok(())
 }
}

impl Storage {
 pub fn new() -> Self {
 Self {}
 }
}

```

-----

#### 7\. Riesgo (`/crates/risk/`)

##### `/crates/risk/Cargo.toml`

``` toml
[package]
name = "risk"
version = "0.1.0"
edition = "2024"

[dependencies]

```

##### `/crates/risk/src/lib.rs`

``` rust
pub mod risk;

pub use risk::Risk;

```

##### `/crates/risk/src/risk.rs`

``` rust
pub struct Risk;

```

-----

#### 8\. Estrategia (`/crates/strategy/`)

##### `/crates/strategy/Cargo.toml`

``` toml
[package]
name = "strategy"
version = "0.1.0"
edition = "2024"

[dependencies]

```

##### `/crates/strategy/src/lib.rs`

``` rust
pub mod strategy;

pub use strategy::Strategy;

```

##### `/crates/strategy/src/strategy.rs`

``` rust
pub struct Strategy;

```

-----

#### 9\. Exchange (`/crates/exchange/`)

##### `/crates/exchange/Cargo.toml`

``` toml
[package]
name = "exchange"
version = "0.1.0"
edition = "2024"

[dependencies]

```

-----

## Ejecución y Pruebas

Para ejecutar la aplicación de terminal:

``` bash
cargo run -p terminal

```

Para ejecutar las pruebas unitarias en todo el espacio de trabajo:

``` bash
cargo test

```

¿Te gustaría que agregue detalles adicionales, como ejemplos de uso o guías de contribución?
