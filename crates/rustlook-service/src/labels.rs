// SPDX-License-Identifier: GPL-3.0-or-later
//! Etiquetas de los mensajes. Con `[labels] sync_to_server` se guardan también
//! en el servidor como palabras clave IMAP; primero allí y después en local,
//! como el resto de acciones.

use crate::{Error, Result, Service};
use std::collections::BTreeSet;

impl Service {
    /// Pone a un mensaje exactamente estas etiquetas (ids de `Label`). Las
    /// palabras clave que no son etiquetas conocidas no se tocan.
    pub async fn set_message_labels(&self, message_id: i64, label_ids: &[i64]) -> Result<()> {
        let (current, wanted, all) = {
            let store = self.store();
            let labels = store.labels()?;
            for id in label_ids {
                if !labels.iter().any(|l| l.id == *id) {
                    return Err(Error::Store(rustlook_store::Error::NotFound));
                }
            }
            let all: BTreeSet<String> = labels.iter().map(|l| l.keyword.to_lowercase()).collect();
            let wanted: BTreeSet<String> = labels
                .iter()
                .filter(|l| label_ids.contains(&l.id))
                .map(|l| l.keyword.to_lowercase())
                .collect();
            (store.message_keywords(message_id)?, wanted, all)
        };
        let mut next: BTreeSet<String> =
            current.iter().filter(|k| !all.contains(*k)).cloned().collect();
        next.extend(wanted.iter().cloned());
        if next == current {
            return Ok(());
        }
        if self.settings().labels.sync_to_server {
            let add: Vec<&str> = next.difference(&current).map(String::as_str).collect();
            let remove: Vec<&str> = current.difference(&next).map(String::as_str).collect();
            let (account, path, uid) = {
                let store = self.store();
                let m = store.message(message_id)?;
                let f = store.folder(m.folder_id)?;
                (store.account(f.account_id)?, f.path, m.uid)
            };
            let mut client = self.imap_connect(&account).await?;
            client.select(&path).await?;
            client.store_keywords(uid, &add, &remove).await?;
            let _ = client.logout().await;
        }
        let next: Vec<String> = next.into_iter().collect();
        self.store().set_keywords(message_id, &next)?;
        Ok(())
    }

    /// Pone o quita una etiqueta de un mensaje.
    pub async fn toggle_message_label(&self, message_id: i64, label_id: i64) -> Result<bool> {
        let mut labels = self.store().message_labels(message_id)?;
        let on = !labels.contains(&label_id);
        if on {
            labels.push(label_id);
        } else {
            labels.retain(|l| *l != label_id);
        }
        self.set_message_labels(message_id, &labels).await?;
        Ok(on)
    }
}
