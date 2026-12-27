// SPDX-License-Identifier: GPL-3.0-or-later
//! Mail providers: IMAP (reading and sync) and SMTP (sending), with password or OAuth 2.0
//! (XOAUTH2), and JMAP for both.

mod client;
pub mod imap;
pub mod invite;
pub mod jmap;
pub mod parse;
pub mod picture;
pub mod receipt;
pub mod secure;
pub mod smtp;
mod xface;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", trf!("could not connect to {host}:{port}: {source}", host = .host, port = .port, source = .source))]
    Connect { host: String, port: u16, source: std::io::Error },
    #[error("{}", trf!("TLS error: {0}", .0))]
    Tls(#[from] native_tls::Error),
    #[error("{}", tr("the server rejected the credentials (username, password or token)"))]
    Auth,
    #[error("{}", trf!("IMAP error: {0}", .0))]
    Imap(#[from] async_imap::error::Error),
    #[error("{}", trf!("I/O error: {0}", .0))]
    Io(#[from] std::io::Error),
    #[error("{}", tr("the server closed the connection"))]
    Closed,
    #[error("{}", trf!("SMTP error: {0}", .0))]
    Smtp(String),
    #[error("{}", trf!("HTTP error: {0}", .0))]
    Http(#[from] reqwest::Error),
    #[error("{}", trf!("the server responded {0}", .0))]
    HttpStatus(u16),
    /// The JMAP server refused something. `kind` is the type of error of RFC 8620.
    #[error("{}", trf!("the JMAP server refused: {0}", .detail))]
    Jmap { kind: String, detail: String },
    #[error("{}", trf!("could not build the message: {0}", .0))]
    Build(String),
    #[error("{}", trf!("unexpected server response: {0}", .0))]
    Protocol(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// The IMAP server answered no; the connection still works.
    pub fn is_refusal(&self) -> bool {
        use async_imap::error::Error as E;
        matches!(self, Error::Imap(E::No(_) | E::Bad(_)))
    }
}

pub use client::MailClient;
pub use rustlook_core::Credential;
use rustlook_i18n::{tr, trf};

/// SASL XOAUTH2 string (not base64-encoded) for Google and Microsoft.
pub fn xoauth2(user: &str, access_token: &str) -> String {
    format!("user={user}\x01auth=Bearer {access_token}\x01\x01")
}

#[cfg(test)]
mod tests {
    #[test]
    fn xoauth2_format() {
        // Example from Google's documentation (before base64).
        assert_eq!(
            super::xoauth2("someuser@example.com", "ya29.vF9dft4qmTc2Nvb3RlckBhdHRhdmlzdGEuY29tCg"),
            "user=someuser@example.com\x01auth=Bearer ya29.vF9dft4qmTc2Nvb3RlckBhdHRhdmlzdGEuY29tCg\x01\x01"
        );
    }
}
