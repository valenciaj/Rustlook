// SPDX-License-Identifier: GPL-3.0-or-later
//! Linux keyring: Secret Service over D-Bus, or the portal if the app is sandboxed.

use crate::{BoxFuture, Error, Result, SecretKind, SecretStore};

/// System keyring (Secret Service over D-Bus, or the portal if the app is sandboxed).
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
