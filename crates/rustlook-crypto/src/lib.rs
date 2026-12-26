// SPDX-License-Identifier: GPL-3.0-or-later
//! Mail encryption and signing: OpenPGP (PGP/MIME, RFC 3156) and S/MIME (RFC 8551).

use rustlook_i18n::trf;

pub mod pgp;
pub mod sealed;
pub mod smime;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("OpenPGP: {0}")]
    Pgp(String),
    #[error("S/MIME: {0}")]
    Smime(String),
    #[error("{}", trf!("could not decrypt: {0}", .0))]
    Decrypt(String),
    #[error("{}", trf!("could not encrypt: {0}", .0))]
    Encrypt(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Status of a signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verification {
    /// Valid signature from a known key.
    Good { signer: String, fingerprint: String },
    /// Signed with a key we do not have.
    UnknownKey,
    /// The signature does not match the content (altered) or cannot be read.
    Bad(String),
}
