// SPDX-License-Identifier: GPL-3.0-or-later
//! Secretos de Rustlook: clave de la base de datos y contraseñas y tokens OAuth de cuentas.
//!
//! En producción se guardan en el llavero del sistema (GNOME Keyring / KWallet vía
//! Secret Service, o el portal en Flatpak) con [`Keyring`]. Para tests, [`MemorySecrets`].

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("error del llavero: {0}")]
    Keyring(#[from] oo7::Error),
    #[error("el secreto guardado no es texto UTF-8")]
    NotUtf8,
    #[error("no se pudieron generar bytes aleatorios: {0}")]
    Random(String),
}

pub type Result<T> = std::result::Result<T, Error>;
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const APP: &str = "rustlook";

/// Qué secreto se quiere leer o guardar.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SecretKind {
    /// Clave de cifrado de la base de datos SQLCipher.
    DatabaseKey,
    /// Contraseña IMAP/SMTP de una cuenta.
    AccountPassword { account_id: i64 },
    /// Tokens OAuth 2.0 de una cuenta (JSON con acceso, refresco y caducidad).
    OAuthTokens { account_id: i64 },
    /// Contraseña de una cuenta CalDAV/CardDAV.
    DavPassword { dav_account_id: i64 },
    /// Parte secreta de una clave OpenPGP o S/MIME propia (JSON).
    CryptoSecret { key_id: i64 },
}

impl SecretKind {
    /// Atributos con los que se busca el secreto en el llavero.
    fn attributes(&self) -> Vec<(&'static str, String)> {
        let mut a = vec![("application", APP.to_string())];
        match self {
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

    fn attribute_map(&self) -> HashMap<&'static str, String> {
        self.attributes().into_iter().collect()
    }
}

/// Almacén de secretos. Es "object safe" para poder compartirlo como `Arc<dyn SecretStore>`.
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

/// Llavero del sistema (Secret Service por D-Bus, o portal si la app está en un sandbox).
pub struct Keyring(oo7::Keyring);

impl Keyring {
    pub async fn new() -> Result<Self> {
        let k = oo7::Keyring::new().await?;
        k.unlock().await?;
        Ok(Self(k))
    }
}

impl SecretStore for Keyring {
    fn get<'a>(&'a self, kind: &'a SecretKind) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(async move {
            let items = self.0.search_items(&kind.attribute_map()).await?;
            let Some(item) = items.first() else { return Ok(None) };
            item.unlock().await?;
            let secret = item.secret().await?;
            let s = std::str::from_utf8(&secret).map_err(|_| Error::NotUtf8)?;
            Ok(Some(s.to_owned()))
        })
    }

    fn set<'a>(
        &'a self,
        kind: &'a SecretKind,
        label: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.0.create_item(label, &kind.attribute_map(), value, true).await?;
            Ok(())
        })
    }

    fn delete<'a>(&'a self, kind: &'a SecretKind) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.0.delete(&kind.attribute_map()).await?;
            Ok(())
        })
    }
}

/// Almacén en memoria para tests y para ejecutar sin llavero.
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

/// Genera una clave aleatoria de 256 bits en hexadecimal (64 caracteres).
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
