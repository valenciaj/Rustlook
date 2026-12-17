// SPDX-License-Identifier: GPL-3.0-or-later
//! Sincronización IMAP incremental de una cuenta.
//!
//! Por carpeta: si cambia UIDVALIDITY se descarta la copia local; se borran
//! los mensajes que ya no están en el servidor, se actualizan las flags y se
//! descargan los UID nuevos en lotes.

use crate::{Result, Service};
use rustlook_mail::imap::ImapClient;
use rustlook_store::FolderSync;
use std::collections::{HashMap, HashSet};

/// Mensajes por petición FETCH.
const BATCH: usize = 50;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub folders: usize,
    pub new_messages: usize,
    pub updated_flags: usize,
    pub deleted: usize,
}

impl Service {
    /// Conecta con el servidor IMAP de la cuenta y la sincroniza.
    pub async fn sync_account(&self, account_id: i64) -> Result<SyncReport> {
        let account = self.store().account(account_id)?;
        let password = self.account_password(account_id).await?;
        let client = ImapClient::connect(&account.imap, &password).await?;
        self.sync_with(account_id, client).await
    }

    /// Sincroniza usando un cliente ya conectado (útil para tests con TLS propio).
    pub async fn sync_with(&self, account_id: i64, mut client: ImapClient) -> Result<SyncReport> {
        let mut report = SyncReport::default();
        let remote = client.list_folders().await?;

        let mut keep = Vec::new();
        let mut selectable = Vec::new();
        for f in &remote {
            let id = self.store().upsert_folder(account_id, &f.path, &f.name, f.role)?;
            keep.push(id);
            if f.selectable {
                selectable.push((id, f.path.clone()));
            }
        }
        self.store().delete_folders_except(account_id, &keep)?;
        report.folders = selectable.len();

        for (folder_id, path) in selectable {
            let status = client.select(&path).await?;
            let saved = self.store().folder_sync_state(folder_id)?;
            if saved.uidvalidity.is_some_and(|v| v != status.uidvalidity) {
                tracing::info!(path, "UIDVALIDITY cambió: se descarta la copia local");
                self.store().clear_folder(folder_id)?;
            }

            let remote_flags: HashMap<u32, _> =
                client.uids_and_flags(&status).await?.into_iter().collect();
            let local = self.store().local_uids(folder_id)?;
            let mut local_uids = HashSet::new();
            {
                let store = self.store();
                for (id, uid, flags) in local {
                    match remote_flags.get(&uid) {
                        None => {
                            store.delete_message(id)?;
                            report.deleted += 1;
                        }
                        Some(f) if *f != flags => {
                            store.set_flags(id, *f)?;
                            report.updated_flags += 1;
                            local_uids.insert(uid);
                        }
                        Some(_) => {
                            local_uids.insert(uid);
                        }
                    }
                }
            }

            let mut new: Vec<u32> =
                remote_flags.keys().copied().filter(|u| !local_uids.contains(u)).collect();
            // Los más recientes primero, para que aparezcan antes en la bandeja.
            new.sort_unstable_by(|a, b| b.cmp(a));
            for chunk in new.chunks(BATCH) {
                let messages = client.fetch_messages(chunk).await?;
                let mut store = self.store();
                for m in &messages {
                    store.upsert_message(folder_id, m)?;
                }
                report.new_messages += messages.len();
            }

            self.store().set_folder_sync_state(
                folder_id,
                FolderSync { uidvalidity: Some(status.uidvalidity), uidnext: status.uidnext },
            )?;
        }

        if let Err(e) = client.logout().await {
            tracing::debug!(error = %e, "logout IMAP");
        }
        Ok(report)
    }
}
