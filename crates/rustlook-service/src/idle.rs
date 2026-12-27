// SPDX-License-Identifier: GPL-3.0-or-later
//! Mail changes as they happen: IMAP IDLE on the inbox and, on the same connection, a look every
//! minute at the other folders (STATUS, without opening them). For JMAP, see `jmap.rs`.

use crate::{Error, Result, Service};
use rustlook_core::FolderRole;
use rustlook_mail::MailClient;
use rustlook_mail::imap::{FolderGlance, ImapClient, RemoteFolder};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// Time between looks at the folders without IDLE. It also uncovers a dead connection (e.g. after
/// suspending the computer) and renews IDLE long before the 29 min allowed by RFC 2177.
const GLANCE_EVERY: Duration = Duration::from_secs(60);
/// With many folders, they are looked at less often: this long for each one.
const GLANCE_PER_FOLDER: Duration = Duration::from_secs(1);
/// Longest wait for an answer.
const ANSWER: Duration = Duration::from_secs(60);
const RETRY_MIN: Duration = Duration::from_secs(10);
const RETRY_MAX: Duration = Duration::from_secs(60);
/// After a wrong password or a withdrawn permission, so that the server does not block the account.
const RETRY_AUTH: Duration = Duration::from_secs(15 * 60);

/// Something has changed on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailChange {
    pub account_id: i64,
    /// Paths of the folders that changed. `None`: any of them (after being disconnected, or if the
    /// folders are not the same ones).
    pub folders: Option<Vec<String>>,
}

/// Fails if `f` takes too long: a connection cut by a suspended computer never answers.
pub(crate) async fn answer<T, E>(f: impl Future<Output = std::result::Result<T, E>>) -> Result<T>
where
    Error: From<E>,
{
    match tokio::time::timeout(ANSWER, f).await {
        Ok(r) => Ok(r?),
        Err(_) => Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()),
    }
}

impl Service {
    /// Watches the account's folders and sends on `changes` those that change on the server.
    /// Reconnects by itself if the connection drops. Ends when the receiver is closed.
    pub async fn watch_mail(&self, account_id: i64, changes: mpsc::Sender<MailChange>) {
        self.watch_mail_every(account_id, changes, GLANCE_EVERY).await;
    }

    /// Like `watch_mail`, choosing how often the other folders are looked at.
    #[doc(hidden)]
    pub async fn watch_mail_every(
        &self,
        account_id: i64,
        changes: mpsc::Sender<MailChange>,
        glance_every: Duration,
    ) {
        let mut retry = RETRY_MIN;
        let mut first = true;
        loop {
            let started = Instant::now();
            let r = tokio::select! {
                r = self.watch_session(account_id, &changes, first, glance_every) => r,
                _ = changes.closed() => return,
            };
            let Err(e) = r else { return };
            // The connection worked for a while: this is a new failure, not the same one.
            if started.elapsed() > GLANCE_EVERY + ANSWER {
                retry = RETRY_MIN;
            }
            let wait = match &e {
                Error::Mail(rustlook_mail::Error::Auth)
                | Error::ReauthRequired(_)
                | Error::MissingPassword(_) => RETRY_AUTH,
                _ => retry,
            };
            tracing::warn!(error = %e, "mail watch interrupted; retrying in {wait:?}");
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = changes.closed() => return,
            }
            retry = (retry * 2).min(RETRY_MAX);
            first = false;
        }
    }

    /// One connection. `Ok` means stop for good.
    async fn watch_session(
        &self,
        account_id: i64,
        changes: &mpsc::Sender<MailChange>,
        first: bool,
        glance_every: Duration,
    ) -> Result<()> {
        let account = self.store().account(account_id)?;
        let mut client = match answer(self.imap_connect(&account)).await? {
            MailClient::Imap(c) => *c,
            MailClient::Jmap(c) => {
                return self.watch_jmap(account_id, *c, changes, first, glance_every).await;
            }
        };
        let folders = answer(client.list_folders()).await?;
        let inbox = folders
            .iter()
            .find(|f| f.role == Some(FolderRole::Inbox))
            .map_or_else(|| "INBOX".to_string(), |f| f.path.clone());
        let idle = answer(client.supports_idle()).await?;
        // With IDLE there is no need to look at the inbox.
        let to_look_at = |folders: Vec<RemoteFolder>| -> Vec<String> {
            let all = folders.into_iter().filter(|f| f.selectable).map(|f| f.path);
            all.filter(|p| !idle || *p != inbox).collect()
        };
        let mut paths = to_look_at(folders);
        let mut seen = HashMap::new();
        glance_all(&mut client, &paths, &mut seen).await?;
        answer(client.select(&inbox)).await?;
        client.take_noticed();
        tracing::info!(folder = %inbox, idle, others = paths.len(), "watching the mail");

        // What arrived before we were watching.
        let missed = if first { Some(vec![inbox.clone()]) } else { None };
        if changes.send(MailChange { account_id, folders: missed }).await.is_err() {
            return Ok(());
        }
        let every = glance_every.max(GLANCE_PER_FOLDER * paths.len() as u32);
        let mut next = Instant::now() + every;
        loop {
            let left = next.saturating_duration_since(Instant::now());
            let mut changed = Vec::new();
            if idle && !left.is_zero() {
                let (c, new) = match tokio::time::timeout(left + ANSWER, client.idle_wait(left))
                    .await
                {
                    Ok(r) => r?,
                    Err(_) => return Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()),
                };
                client = c;
                if new {
                    changed.push(inbox.clone());
                }
            } else {
                tokio::time::sleep(left).await;
            }
            let mut other_folders = false;
            if Instant::now() >= next {
                let now = to_look_at(answer(client.list_folders()).await?);
                // Some folder was created, renamed or deleted.
                other_folders = now != paths;
                paths = now;
                changed.extend(glance_all(&mut client, &paths, &mut seen).await?);
                next = Instant::now() + every;
            }
            // Said by the server between one IDLE and the next.
            if client.take_noticed() && !changed.contains(&inbox) {
                changed.push(inbox.clone());
            }
            if !other_folders && changed.is_empty() {
                continue;
            }
            let folders = if other_folders { None } else { Some(changed) };
            if changes.send(MailChange { account_id, folders }).await.is_err() {
                return Ok(());
            }
        }
    }
}

/// Looks at the folders and returns those that are not as in `seen`, which it updates.
async fn glance_all(
    client: &mut ImapClient,
    paths: &[String],
    seen: &mut HashMap<String, FolderGlance>,
) -> Result<Vec<String>> {
    let mut changed = Vec::new();
    for p in paths {
        let now = match answer(client.glance(p)).await {
            Ok(g) => g,
            // Deleted or renamed meanwhile, or without permission: the others are still watched.
            Err(Error::Mail(e)) if e.is_refusal() => {
                tracing::debug!(folder = %p, error = %e, "folder not looked at");
                if seen.remove(p).is_some() {
                    changed.push(p.clone());
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        if seen.insert(p.clone(), now).is_some_and(|before| before != now) {
            changed.push(p.clone());
        }
    }
    Ok(changed)
}
