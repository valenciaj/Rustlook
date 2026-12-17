// SPDX-License-Identifier: GPL-3.0-or-later
//! Modelos de dominio compartidos por la UI, la API y el almacenamiento.

pub mod config;
pub mod model;

pub use model::*;

/// Error común del núcleo.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no encontrado: {0}")]
    NotFound(String),
    #[error("dato no válido: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;
