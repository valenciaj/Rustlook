// SPDX-License-Identifier: GPL-3.0-or-later
//! Modelos de dominio (correo, calendario, contactos) compartidos por la UI, la API y el almacenamiento.

pub mod config;
pub mod feeds;
pub mod labels;
pub mod model;
pub mod pim;
pub mod schedule;
pub mod thread;

pub use feeds::*;
pub use labels::*;
pub use model::*;
pub use pim::*;
pub use schedule::*;
pub use thread::Thread;

/// Error común del núcleo.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no encontrado: {0}")]
    NotFound(String),
    #[error("dato no válido: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;
