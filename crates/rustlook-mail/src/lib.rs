// SPDX-License-Identifier: GPL-3.0-or-later
//! Proveedores de correo. De momento, IMAP (lectura y sincronización).

pub mod imap;
pub mod parse;
pub mod smtp;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no se pudo conectar con {host}:{port}: {source}")]
    Connect { host: String, port: u16, source: std::io::Error },
    #[error("error TLS: {0}")]
    Tls(#[from] native_tls::Error),
    #[error("el servidor rechazó el usuario o la contraseña")]
    Auth,
    #[error("error IMAP: {0}")]
    Imap(#[from] async_imap::error::Error),
    #[error("error de E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("el servidor cerró la conexión")]
    Closed,
    #[error("error SMTP: {0}")]
    Smtp(String),
    #[error("no se pudo construir el mensaje: {0}")]
    Build(String),
    #[error("respuesta inesperada del servidor: {0}")]
    Protocol(String),
}

pub type Result<T> = std::result::Result<T, Error>;
