// SPDX-License-Identifier: GPL-3.0-or-later
//! Rustlook secrets: database key, and account passwords and OAuth tokens.
//!
//! In production they are stored in the system keyring with [`Keyring`]: GNOME Keyring / KWallet
//! via Secret Service (or the portal in Flatpak) on Linux, the login Keychain on macOS, and
//! files encrypted with DPAPI on Windows. For tests, [`MemorySecrets`].

use rustlook_i18n::{tr, trf};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Keyring;
#[cfg(target_os = "linux")]
mod secret_service;
#[cfg(target_os = "linux")]
pub use secret_service::Keyring;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Keyring;

#[cfg(target_os = "linux")]
type BackendError = oo7::Error;
#[cfg(target_os = "macos")]
type BackendError = security_framework::base::Error;
#[cfg(windows)]
type BackendError = std::io::Error;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", trf!("keyring error: {0}", .0))]
    Keyring(#[from] BackendError),
    #[cfg(target_os = "linux")]
    #[error("{}", trf!("keyring error: {0}", .0))]
    Portal(String),
    #[error("{}", tr("the stored secret is not UTF-8 text"))]
    NotUtf8,
    #[error("{}", trf!("could not generate random bytes: {0}", .0))]
    Random(String),
}

pub type Result<T> = std::result::Result<T, Error>;
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const APP: &str = "rustlook";

/// Which secret to read or store.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SecretKind {
    /// Encryption key of the SQLCipher database.
    DatabaseKey,
    /// IMAP/SMTP password of an account.
    AccountPassword { account_id: i64 },
    /// OAuth 2.0 tokens of an account (JSON with access, refresh and expiry).
    OAuthTokens { account_id: i64 },
    /// Password of a CalDAV/CardDAV account.
    DavPassword { dav_account_id: i64 },
    /// Secret part of an own OpenPGP or S/MIME key (JSON).
    CryptoSecret { key_id: i64 },
    /// Secret key of the S3 storage.
    StorageKey,
    /// Code shared by the user's devices, which encrypts what they sync.
    DeviceSyncCode,
    /// Password of the automatic backups.
    BackupPassword,
    /// API key of TypeSafe, which detects the language of the messages (Jev).
    JevKey,
    /// API key of OpenAI, which translates them.
    OpenAiKey,
}

impl SecretKind {
    /// Name and identifier (0 if there is only one of its kind), to store the secret in a backup.
    pub fn parts(&self) -> (&'static str, i64) {
        match *self {
            SecretKind::DatabaseKey => ("database-key", 0),
            SecretKind::AccountPassword { account_id } => ("account-password", account_id),
            SecretKind::OAuthTokens { account_id } => ("oauth-tokens", account_id),
            SecretKind::DavPassword { dav_account_id } => ("dav-password", dav_account_id),
            SecretKind::CryptoSecret { key_id } => ("crypto-secret", key_id),
            SecretKind::StorageKey => ("storage-key", 0),
            SecretKind::BackupPassword => ("backup-password", 0),
            SecretKind::JevKey => ("jev-key", 0),
            SecretKind::OpenAiKey => ("openai-key", 0),
            SecretKind::DeviceSyncCode => ("device-sync-code", 0),
        }
    }

    /// The opposite of [`parts`](Self::parts). `None` if this version does not know it, and for
    /// the database key, which is not in the backups.
    pub fn from_parts(name: &str, id: i64) -> Option<Self> {
        Some(match name {
            "account-password" => SecretKind::AccountPassword { account_id: id },
            "oauth-tokens" => SecretKind::OAuthTokens { account_id: id },
            "dav-password" => SecretKind::DavPassword { dav_account_id: id },
            "crypto-secret" => SecretKind::CryptoSecret { key_id: id },
            "storage-key" => SecretKind::StorageKey,
            "backup-password" => SecretKind::BackupPassword,
            "jev-key" => SecretKind::JevKey,
            "openai-key" => SecretKind::OpenAiKey,
            "device-sync-code" => SecretKind::DeviceSyncCode,
            _ => return None,
        })
    }

    /// Attributes used to look up the secret in the keyring.
    fn attributes(&self) -> Vec<(&'static str, String)> {
        let mut a = vec![("application", APP.to_string())];
        match self {
            SecretKind::DeviceSyncCode => a.push(("kind", "device-sync-code".into())),
            SecretKind::StorageKey => a.push(("kind", "storage-key".into())),
            SecretKind::BackupPassword => a.push(("kind", "backup-password".into())),
            SecretKind::JevKey => a.push(("kind", "jev-key".into())),
            SecretKind::OpenAiKey => a.push(("kind", "openai-key".into())),
            SecretKind::DatabaseKey => a.push(("kind", "database-key".into())),
            SecretKind::AccountPassword { account_id } => {
                a.push(("kind", "account-password".into()));
                a.push(("account-id", account_id.to_string()));
            }
            SecretKind::OAuthTokens { account_id } => {
                a.push(("kind", "oauth-tokens".into()));
                a.push(("account-id", account_id.to_string()));
            }
            SecretKind::DavPassword { dav_account_id } => {
                a.push(("kind", "dav-password".into()));
                a.push(("dav-account-id", dav_account_id.to_string()));
            }
            SecretKind::CryptoSecret { key_id } => {
                a.push(("kind", "crypto-secret".into()));
                a.push(("key-id", key_id.to_string()));
            }
        }
        a
    }

    /// Attributes as a map (used by the Secret Service backend).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn attribute_map(&self) -> HashMap<&'static str, String> {
        self.attributes().into_iter().collect()
    }
}

/// Secret store. It is object safe so it can be shared as `Arc<dyn SecretStore>`.
pub trait SecretStore: Send + Sync {
    fn get<'a>(&'a self, kind: &'a SecretKind) -> BoxFuture<'a, Result<Option<String>>>;
    fn set<'a>(
        &'a self,
        kind: &'a SecretKind,
        label: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<()>>;
    fn delete<'a>(&'a self, kind: &'a SecretKind) -> BoxFuture<'a, Result<()>>;
}

/// In-memory store for tests and for running without a keyring.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<SecretKind, String>>);

impl SecretStore for MemorySecrets {
    fn get<'a>(&'a self, kind: &'a SecretKind) -> BoxFuture<'a, Result<Option<String>>> {
        let v = self.0.lock().unwrap().get(kind).cloned();
        Box::pin(async move { Ok(v) })
    }

    fn set<'a>(
        &'a self,
        kind: &'a SecretKind,
        _label: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        self.0.lock().unwrap().insert(kind.clone(), value.to_owned());
        Box::pin(async { Ok(()) })
    }

    fn delete<'a>(&'a self, kind: &'a SecretKind) -> BoxFuture<'a, Result<()>> {
        self.0.lock().unwrap().remove(kind);
        Box::pin(async { Ok(()) })
    }
}

/// Generates a random 256-bit key in hexadecimal (64 characters).
pub fn generate_key() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| Error::Random(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_random_and_long() {
        let (a, b) = (generate_key().unwrap(), generate_key().unwrap());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }

    #[test]
    fn attributes_identify_account() {
        let a = SecretKind::AccountPassword { account_id: 7 }.attribute_map();
        assert_eq!(a["application"], "rustlook");
        assert_eq!(a["account-id"], "7");
    }

    #[test]
    fn parts_roundtrip() {
        for k in [
            SecretKind::AccountPassword { account_id: 7 },
            SecretKind::OAuthTokens { account_id: 7 },
            SecretKind::DavPassword { dav_account_id: 7 },
            SecretKind::CryptoSecret { key_id: 7 },
            SecretKind::StorageKey,
            SecretKind::BackupPassword,
            SecretKind::JevKey,
            SecretKind::OpenAiKey,
        ] {
            let (name, id) = k.parts();
            assert_eq!(SecretKind::from_parts(name, id), Some(k.clone()));
            assert!(k.attributes().contains(&("kind", name.to_string())));
        }
        assert_eq!(SecretKind::from_parts("database-key", 0), None);
    }

    #[tokio::test]
    async fn memory_roundtrip() {
        let s = MemorySecrets::default();
        let k = SecretKind::DatabaseKey;
        assert_eq!(s.get(&k).await.unwrap(), None);
        s.set(&k, "x", "v").await.unwrap();
        assert_eq!(s.get(&k).await.unwrap().as_deref(), Some("v"));
        s.delete(&k).await.unwrap();
        assert_eq!(s.get(&k).await.unwrap(), None);
    }
}
