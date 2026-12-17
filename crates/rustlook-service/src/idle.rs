// SPDX-License-Identifier: GPL-3.0-or-later
//! Correo nuevo al instante con IMAP IDLE sobre la bandeja de entrada.

use crate::{Result, Service};
use rustlook_core::FolderRole;
use std::time::Duration;
use tokio::sync::mpsc;

/// Renovamos IDLE antes de los 29 min que permite la RFC 2177.
const IDLE_TIMEOUT: Duration = Duration::from_secs(25 * 60);
const RETRY_MIN: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(5 * 60);

impl Service {
    /// Vigila la bandeja de entrada y envía `()` por `changes` cada vez que el
    /// servidor avisa de cambios. Reconecta solo si se corta la conexión.
    /// Termina cuando se cierra el receptor o si el servidor no admite IDLE
    /// (entonces queda la sincronización periódica).
    pub async fn watch_inbox(&self, account_id: i64, changes: mpsc::Sender<()>) {
        let mut retry = RETRY_MIN;
        loop {
            match self.idle_session(account_id, &changes).await {
                Ok(()) => return,
                Err(e) => {
                    tracing::warn!(error = %e, "IDLE interrumpido; reintento en {retry:?}");
                    tokio::select! {
                        _ = tokio::time::sleep(retry) => {}
                        _ = changes.closed() => return,
                    }
                    retry = (retry * 2).min(RETRY_MAX);
                }
            }
        }
    }

    /// Una conexión IDLE. `Ok` significa parar del todo.
    async fn idle_session(&self, account_id: i64, changes: &mpsc::Sender<()>) -> Result<()> {
        let (account, inbox) = {
            let store = self.store();
            let account = store.account(account_id)?;
            let inbox = store
                .folders(account_id)?
                .into_iter()
                .find(|f| f.role == Some(FolderRole::Inbox))
                .map(|f| f.path)
                .unwrap_or_else(|| "INBOX".into());
            (account, inbox)
        };
        let mut client = self.imap_connect(&account).await?;
        if !client.supports_idle().await? {
            tracing::info!("el servidor no admite IDLE; solo sincronización periódica");
            return Ok(());
        }
        client.select(&inbox).await?;
        tracing::info!(folder = %inbox, "IDLE activo");
        loop {
            let (c, changed) = tokio::select! {
                r = client.idle_wait(IDLE_TIMEOUT) => r?,
                _ = changes.closed() => return Ok(()),
            };
            client = c;
            if changed && changes.send(()).await.is_err() {
                return Ok(());
            }
        }
    }
}
