// SPDX-License-Identifier: GPL-3.0-or-later
//! Cifrado y firma de correo: OpenPGP (PGP/MIME, RFC 3156) y S/MIME (RFC 8551).

pub mod pgp;
pub mod smime;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("OpenPGP: {0}")]
    Pgp(String),
    #[error("S/MIME: {0}")]
    Smime(String),
    #[error("no se pudo descifrar: {0}")]
    Decrypt(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Estado de una firma.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verification {
    /// Firma válida de una clave conocida.
    Good { signer: String, fingerprint: String },
    /// Firmado con una clave que no tenemos.
    UnknownKey,
    /// La firma no cuadra con el contenido (alterado) o no se puede leer.
    Bad(String),
}
