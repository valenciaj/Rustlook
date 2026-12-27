// SPDX-License-Identifier: GPL-3.0-or-later
//! Accounts that use JMAP: the numbers of their messages, kept in the database, and the watch for
//! changes. Everything else is common to IMAP (see `rustlook_mail::MailClient`).

use crate::idle::{MailChange, answer};
use crate::{Result, Service};
use rustlook_mail::jmap::{Events, JmapClient, Numbers};
use rustlook_store::Store;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// After a notice, others usually come right behind.
const SETTLE: Duration = Duration::from_millis(300);

pub(crate) struct AccountNumbers {
    pub store: Arc<Mutex<Store>>,
    pub account_id: i64,
}

impl AccountNumbers {
    fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Numbers for AccountNumbers {
    fn uids(&self, ids: &[String]) -> io::Result<Vec<u32>> {
        self.store().jmap_uids(self.account_id, ids).map_err(io::Error::other)
    }

    fn ids(&self, uids: &[u32]) -> io::Result<Vec<(u32, String)>> {
        self.store().jmap_ids(self.account_id, uids).map_err(io::Error::other)
    }

    fn state_number(&self, state: &str) -> io::Result<u64> {
        self.store().jmap_state_number(self.account_id, state).map_err(io::Error::other)
    }

    fn state(&self, number: u64) -> io::Result<Option<String>> {
        self.store().jmap_state(self.account_id, number).map_err(io::Error::other)
    }
}

impl Service {
    /// Like the IMAP watch, with the notices the server sends and, in case it sends none, a look
    /// every so often.
    pub(crate) async fn watch_jmap(
        &self,
        account_id: i64,
        mut client: JmapClient,
        changes: &mpsc::Sender<MailChange>,
        first: bool,
        look_every: Duration,
    ) -> Result<()> {
        // From here on, changes are counted.
        answer(client.changed_folders()).await?;
        let mut events = open(&client).await;
        tracing::info!(account_id, notices = events.is_some(), "watching the mail (JMAP)");
        let missed = if first { Some(vec!["INBOX".to_string()]) } else { None };
        if changes.send(MailChange { account_id, folders: missed }).await.is_err() {
            return Ok(());
        }
        let mut next = Instant::now() + look_every;
        loop {
            let notice = async {
                match &mut events {
                    Some(e) => e.changed().await.unwrap_or(false),
                    None => std::future::pending().await,
                }
            };
            match tokio::time::timeout_at(next, notice).await {
                Ok(true) => tokio::time::sleep(SETTLE).await,
                // Closed: until the next look, when it is opened again.
                Ok(false) => {
                    events = None;
                    continue;
                }
                Err(_) => {
                    if events.as_ref().is_none_or(Events::is_dead) {
                        events = open(&client).await;
                    }
                }
            }
            let folders = answer(client.changed_folders()).await?;
            next = Instant::now() + look_every;
            if folders.as_ref().is_some_and(Vec::is_empty) {
                continue;
            }
            if changes.send(MailChange { account_id, folders }).await.is_err() {
                return Ok(());
            }
        }
    }
}

async fn open(client: &JmapClient) -> Option<Events> {
    match client.events().await {
        Ok(e) => Some(e),
        Err(e) => {
            tracing::debug!(error = %e, "no notices from the JMAP server");
            None
        }
    }
}
