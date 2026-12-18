// SPDX-License-Identifier: GPL-3.0-or-later
//! Proveedores de correo: IMAP (lectura y sincronización) y SMTP (envío), con
//! contraseña o con OAuth 2.0 (XOAUTH2).

pub mod imap;
pub mod parse;
pub mod secure;
pub mod smtp;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no se pudo conectar con {host}:{port}: {source}")]
    Connect { host: String, port: u16, source: std::io::Error },
    #[error("error TLS: {0}")]
    Tls(#[from] native_tls::Error),
    #[error("el servidor rechazó las credenciales (usuario, contraseña o token)")]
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

pub use rustlook_core::Credential;

/// Cadena SASL XOAUTH2 (sin codificar en base64) de Google y Microsoft.
pub fn xoauth2(user: &str, access_token: &str) -> String {
    format!("user={user}\x01auth=Bearer {access_token}\x01\x01")
}

#[cfg(test)]
mod tests {
    #[test]
    fn xoauth2_format() {
        // Ejemplo de la documentación de Google (antes de base64).
        assert_eq!(
            super::xoauth2("someuser@example.com", "ya29.vF9dft4qmTc2Nvb3RlckBhdHRhdmlzdGEuY29tCg"),
            "user=someuser@example.com\x01auth=Bearer ya29.vF9dft4qmTc2Nvb3RlckBhdHRhdmlzdGEuY29tCg\x01\x01"
        );
    }
}
