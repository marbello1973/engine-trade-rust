//! Capa de dominio del negocio: reglas puras del arbitraje triangular.
//!
//! Este crate concentra la lógica de negocio que antes estaba repartida entre
//! `apps/terminal` (cálculo de tamaños de orden), `strategy` (ruta y comisiones),
//! `exchange` (filtros de símbolo) y las distintas llamadas "a mano" al entorno.
//! No depende de red, TUI ni infraestructura: solo `models` y tipos primitivos.
pub mod cycle;
pub mod discovery;
pub mod evaluate;
pub mod path;
pub mod portfolio;
pub mod ranking;
pub mod rules;
pub mod ticker;
