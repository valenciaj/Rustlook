// SPDX-License-Identifier: GPL-3.0-or-later
//! Linux keyring: Secret Service over D-Bus, or the portal if the app is sandboxed.

use crate::{BoxFuture, Error, Result, SecretKind, SecretStore};
use gio::glib;
use gio::prelude::*;
use rustlook_i18n::tr;
use std::io::Read;
use std::os::unix::net::UnixStream;

/// System keyring (Secret Service over D-Bus, or the portal if the app is sandboxed).
pub struct Keyring(oo7::Keyring);

impl Keyring {
    pub async fn new() -> Result<Self> {
        let k = if std::path::Path::new("/.flatpak-info").exists() {
            let secret = tokio::task::spawn_blocking(portal_secret)
                .await
                .map_err(|e| Error::Portal(e.to_string()))??;
            // The file `oo7` uses when it is the one that asks the portal.
            let path = glib::user_data_dir().join("keyrings/default.keyring");
            oo7::Keyring::sandboxed_with_path(path, secret.into()).await?
        } else {
            oo7::Keyring::new().await?
        };
        k.unlock().await?;
        Ok(Self(k))
    }
}

/// Asks the secret portal for the key of Rustlook's own keyring file, inside Flatpak.
///
/// `oo7` can do it, but its D-Bus library sends its first messages before the server answers, and
/// the Flatpak of Ubuntu 24.04 and Debian 12 (xdg-dbus-proxy before 0.1.6) rejects them. GIO waits.
fn portal_secret() -> Result<Vec<u8>> {
    let portal = |e: glib::Error| Error::Portal(e.message().to_string());
    let io = |e: std::io::Error| Error::Portal(e.to_string());
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).map_err(portal)?;
    let (mut ours, theirs) = UnixStream::pair().map_err(io)?;
    let fds = gio::UnixFDList::new();
    let handle = glib::variant::Handle(fds.append(&theirs).map_err(portal)?);
    bus.call_with_unix_fd_list_sync(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Secret",
        "RetrieveSecret",
        Some(&(handle, glib::VariantDict::new(None)).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        Some(&fds),
        gio::Cancellable::NONE,
    )
    .map_err(portal)?;
    // The portal writes the key and closes its end, once the user unlocks the keyring if needed.
    drop((theirs, fds));
    let mut secret = Vec::new();
    ours.read_to_end(&mut secret).map_err(io)?;
    if secret.is_empty() {
        return Err(Error::Portal(tr("the system did not give the key").into()));
    }
    Ok(secret)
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
