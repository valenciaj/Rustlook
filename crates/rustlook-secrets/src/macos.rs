// SPDX-License-Identifier: GPL-3.0-or-later
//! macOS keyring: generic passwords in the user's login Keychain.

use crate::{APP, BoxFuture, Error, Result, SecretKind, SecretStore};
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};

/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

/// System keyring (the login Keychain).
pub struct Keyring(());

impl Keyring {
    pub async fn new() -> Result<Self> {
        Ok(Self(()))
    }
}

/// Keychain account name of a secret, such as `account-password/7`.
fn account(kind: &SecretKind) -> String {
    let attributes = kind.attributes();
    // The first attribute is the application, which is already the Keychain service.
    attributes[1..].iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>().join("/")
}

impl SecretStore for Keyring {
    fn get<'a>(&'a self, kind: &'a SecretKind) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(async move {
            match get_generic_password(APP, &account(kind)) {
                Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| Error::NotUtf8),
                Err(e) if e.code() == NOT_FOUND => Ok(None),
                Err(e) => Err(e.into()),
            }
        })
    }

    fn set<'a>(
        &'a self,
        kind: &'a SecretKind,
        _label: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            set_generic_password(APP, &account(kind), value.as_bytes())?;
            Ok(())
        })
    }

    fn delete<'a>(&'a self, kind: &'a SecretKind) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            match delete_generic_password(APP, &account(kind)) {
                Err(e) if e.code() != NOT_FOUND => Err(e.into()),
                _ => Ok(()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_names() {
        assert_eq!(account(&SecretKind::DatabaseKey), "database-key");
        assert_eq!(account(&SecretKind::AccountPassword { account_id: 7 }), "account-password/7");
    }

    /// Uses the real Keychain, with an id that no real account has.
    #[tokio::test]
    #[ignore = "writes to the user's Keychain; the CI runs it"]
    async fn keychain_roundtrip() {
        let k = Keyring::new().await.unwrap();
        let kind = SecretKind::AccountPassword { account_id: -1 };
        k.delete(&kind).await.unwrap();
        assert_eq!(k.get(&kind).await.unwrap(), None);
        k.set(&kind, "test", "one").await.unwrap();
        k.set(&kind, "test", "two").await.unwrap();
        assert_eq!(k.get(&kind).await.unwrap().as_deref(), Some("two"));
        k.delete(&kind).await.unwrap();
        assert_eq!(k.get(&kind).await.unwrap(), None);
    }
}
