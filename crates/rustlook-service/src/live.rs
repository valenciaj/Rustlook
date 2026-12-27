// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendar, contacts and tasks without waiting for the periodic sync: what changes here is
//! uploaded within seconds, and the servers are asked every minute whether something has changed.
//! (CalDAV, CardDAV and Graph cannot notify a desktop program: they need a public web address.)

use crate::dav::DavSyncReport;
use crate::{Error, Result, Service};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// Time between questions to the servers.
const ASK_EVERY: Duration = Duration::from_secs(60);
/// Quiet time before uploading, so that several changes in a row go together.
const QUIET: Duration = Duration::from_secs(2);
/// Even if the changes do not stop, they are uploaded after this long.
const QUIET_MAX: Duration = Duration::from_secs(15);
/// After a wrong password or a withdrawn permission, so that the server does not block the account.
const RETRY_AUTH: Duration = Duration::from_secs(15 * 60);

/// Result of each account synced: `(id, result)`.
pub type DavResults = Vec<(i64, Result<DavSyncReport>)>;

fn is_auth(e: &Error) -> bool {
    matches!(
        e,
        Error::ReauthRequired(_)
            | Error::MissingPassword(_)
            | Error::Dav(rustlook_dav::Error::Auth)
            | Error::Graph(crate::graph::Error::Auth)
    )
}

impl Service {
    /// Keeps the calendars and address books up to date and sends on `done` the result of each
    /// round. Does nothing while `calendar.instant` is off. Ends when the receiver is closed.
    pub async fn watch_dav(&self, done: mpsc::Sender<DavResults>) {
        let mut next = Instant::now() + ASK_EVERY;
        // Accounts that are left alone until then.
        let mut resting: HashMap<i64, Instant> = HashMap::new();
        loop {
            let changed_here = tokio::select! {
                _ = self.pim_changed.notified() => true,
                _ = tokio::time::sleep_until(next) => false,
                _ = done.closed() => return,
            };
            if changed_here {
                let limit = Instant::now() + QUIET_MAX;
                while Instant::now() < limit
                    && tokio::time::timeout(QUIET, self.pim_changed.notified()).await.is_ok()
                {
                }
            } else {
                next = Instant::now() + ASK_EVERY;
            }
            if !self.settings().calendar.instant {
                continue;
            }
            let ids = if changed_here {
                self.store().dav_accounts_to_upload().map_err(Error::from)
            } else {
                self.dav_accounts().map(|v| v.into_iter().map(|a| a.id).collect())
            };
            let now = Instant::now();
            resting.retain(|_, until| *until > now);
            let mut results = DavResults::new();
            for id in ids.unwrap_or_default() {
                if resting.contains_key(&id) {
                    continue;
                }
                let r = self.sync_dav(id).await;
                if r.as_ref().is_err_and(is_auth) {
                    resting.insert(id, Instant::now() + RETRY_AUTH);
                }
                results.push((id, r));
            }
            if !results.is_empty() && done.send(results).await.is_err() {
                return;
            }
        }
    }
}
