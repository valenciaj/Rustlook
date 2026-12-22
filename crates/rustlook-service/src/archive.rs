// SPDX-License-Identifier: GPL-3.0-or-later
//! Archive: the Archive button and automatic archiving by date.
//!
//! As in Thunderbird, the archive can be split into subfolders by year or by
//! year and month of the message date (`Archive/2025/2025-03`). Missing
//! subfolders are created on the server.

use crate::{Error, Result, Service};
use chrono::{DateTime, Datelike, Local, Utc};
use rustlook_core::config::{ArchiveConfig, ArchiveGranularity};
use rustlook_core::{Folder, FolderRole};
use rustlook_i18n::tr;
use rustlook_mail::imap::ImapClient;
use rustlook_store::ArchiveCandidate;
use std::collections::{BTreeMap, HashMap};

/// Messages per MOVE command.
const CHUNK: usize = 200;

/// Path of the folder where a message with that date goes.
pub fn archive_path(
    base: &str,
    delimiter: Option<&str>,
    granularity: ArchiveGranularity,
    date: DateTime<Utc>,
) -> String {
    let d = date.with_timezone(&Local);
    let Some(sep) = delimiter else { return base.into() };
    match granularity {
        ArchiveGranularity::Single => base.into(),
        ArchiveGranularity::Yearly => format!("{base}{sep}{}", d.year()),
        ArchiveGranularity::Monthly => {
            format!("{base}{sep}{y}{sep}{y}-{m:02}", y = d.year(), m = d.month())
        }
    }
}

/// Is the folder the archive one or inside it? (separator `/` or `.`)
fn inside(path: &str, archive: &str) -> bool {
    path.strip_prefix(archive).is_some_and(|r| r.is_empty() || r.starts_with(['/', '.']))
}

/// Folders checked by automatic archiving according to the settings.
fn auto_folders<'a>(folders: &'a [Folder], archive: &Folder, c: &ArchiveConfig) -> Vec<&'a Folder> {
    folders
        .iter()
        .filter(|f| match f.role {
            Some(FolderRole::Inbox) => c.inbox,
            Some(FolderRole::Sent) => c.sent,
            None => c.other_folders && !inside(&f.path, &archive.path),
            _ => false,
        })
        .collect()
}

fn no_archive() -> Error {
    Error::Action(tr("the account has no archive folder").into())
}

impl Service {
    fn archive_folder(&self, account_id: i64) -> Result<Option<Folder>> {
        let store = self.store();
        Ok(store.folders(account_id)?.into_iter().find(|f| f.role == Some(FolderRole::Archive)))
    }

    /// Archives: moves to the archive folder (or to its subfolder by date).
    pub async fn archive_message(&self, message_id: i64) -> Result<()> {
        self.archive_messages(&[message_id]).await.map(|_| ())
    }

    /// Archives several messages (possibly from different accounts). Returns how many were moved.
    pub async fn archive_messages(&self, ids: &[i64]) -> Result<usize> {
        let mut by_account: BTreeMap<i64, Vec<ArchiveCandidate>> = BTreeMap::new();
        let mut from_junk = Vec::new();
        {
            let store = self.store();
            for &id in ids {
                let m = store.message(id)?;
                let f = store.folder(m.folder_id)?;
                if f.role == Some(FolderRole::Junk) {
                    from_junk.push(id);
                }
                by_account.entry(f.account_id).or_default().push(ArchiveCandidate {
                    id,
                    folder_id: f.id,
                    uid: m.uid,
                    date: m.date,
                });
            }
        }
        // Taking something out of Junk teaches the filter that it is not spam.
        for id in from_junk {
            if let Err(e) = self.train_spam(id, false) {
                tracing::warn!(error = %e, "the spam filter could not learn");
            }
        }
        let mut n = 0;
        for (account_id, items) in by_account {
            if self.archive_folder(account_id)?.is_none() {
                return Err(no_archive());
            }
            let account = self.store().account(account_id)?;
            let mut client = self.imap_connect(&account).await?;
            let r = self.archive_with(account_id, &mut client, items).await;
            let _ = client.logout().await;
            n += r?;
        }
        Ok(n)
    }

    /// Moves an account's messages to its archive with an already connected client.
    async fn archive_with(
        &self,
        account_id: i64,
        client: &mut ImapClient,
        items: Vec<ArchiveCandidate>,
    ) -> Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let archive = self.archive_folder(account_id)?.ok_or_else(no_archive)?;
        let granularity = self.settings().archive.granularity;
        let delimiter = match granularity {
            ArchiveGranularity::Single => None,
            _ => Some(client.delimiter().await?),
        };
        let delimiter = delimiter.as_deref();
        let (paths, known): (HashMap<i64, String>, Vec<String>) = {
            let store = self.store();
            let folders = store.folders(account_id)?;
            (
                folders.iter().map(|f| (f.id, f.path.clone())).collect(),
                folders.into_iter().map(|f| f.path).collect(),
            )
        };
        // (source folder, destination) → messages
        let mut groups: BTreeMap<(String, String), Vec<ArchiveCandidate>> = BTreeMap::new();
        for it in items {
            let src = paths.get(&it.folder_id).cloned().ok_or(rustlook_store::Error::NotFound)?;
            if inside(&src, &archive.path) {
                continue; // already archived
            }
            let dst = archive_path(&archive.path, delimiter, granularity, it.date);
            groups.entry((src, dst)).or_default().push(it);
        }
        let mut created: Vec<String> = Vec::new();
        let mut n = 0;
        for ((src, dst), items) in groups {
            if !known.contains(&dst) && !created.contains(&dst) {
                self.create_archive_folder(account_id, client, &archive.path, &dst, delimiter)
                    .await?;
                created.push(dst.clone());
            }
            client.select(&src).await?;
            for chunk in items.chunks(CHUNK) {
                let uids: Vec<u32> = chunk.iter().map(|c| c.uid).collect();
                client.move_messages(&uids, &dst).await?;
                // The copy in the destination will arrive with the next sync (new UID).
                let store = self.store();
                for c in chunk {
                    store.delete_message(c.id)?;
                }
                n += chunk.len();
            }
        }
        Ok(n)
    }

    /// Creates on the server (and locally) the subfolder and any missing parents.
    async fn create_archive_folder(
        &self,
        account_id: i64,
        client: &mut ImapClient,
        base: &str,
        path: &str,
        delimiter: Option<&str>,
    ) -> Result<()> {
        let Some(sep) = delimiter else { return Ok(()) };
        let rest = path.strip_prefix(base).unwrap_or_default().trim_start_matches(sep);
        let mut current = base.to_string();
        for part in rest.split(sep).filter(|p| !p.is_empty()) {
            current = format!("{current}{sep}{part}");
            if self.store().folders(account_id)?.iter().any(|f| f.path == current) {
                continue;
            }
            if let Err(e) = client.create_folder(&current).await {
                // It may exist on the server without being here yet.
                let exists = client.list_folders().await?.iter().any(|f| f.path == current);
                if !exists {
                    return Err(e.into());
                }
            }
            if let Err(e) = client.subscribe(&current).await {
                tracing::debug!(error = %e, current, "could not subscribe");
            }
            self.store().upsert_folder(account_id, &current, part, None)?;
        }
        Ok(())
    }

    /// Messages of the account that automatic archiving would move now.
    pub fn auto_archive_candidates(&self, account_id: i64) -> Result<Vec<ArchiveCandidate>> {
        let c = self.settings().archive;
        let Some(archive) = self.archive_folder(account_id)? else { return Ok(Vec::new()) };
        let before = Utc::now() - chrono::Duration::days(c.older_than_days.into());
        let store = self.store();
        let folders = store.folders(account_id)?;
        let mut out = Vec::new();
        for f in auto_folders(&folders, &archive, &c) {
            out.extend(store.archive_candidates(f.id, before, c.keep_unread, c.keep_flagged)?);
        }
        Ok(out)
    }

    /// How many messages would be archived now, across all accounts.
    pub fn auto_archive_pending(&self) -> Result<usize> {
        let ids: Vec<i64> = self.store().accounts()?.iter().map(|a| a.id).collect();
        ids.into_iter().map(|id| self.auto_archive_candidates(id).map(|v| v.len())).sum()
    }

    /// Archives an account's old mail now (even if automatic archiving is off).
    pub async fn auto_archive(&self, account_id: i64) -> Result<usize> {
        let items = self.auto_archive_candidates(account_id)?;
        if items.is_empty() {
            return Ok(0);
        }
        let account = self.store().account(account_id)?;
        let mut client = self.imap_connect(&account).await?;
        let r = self.archive_with(account_id, &mut client, items).await;
        let _ = client.logout().await;
        r
    }

    /// Archives the old mail of every account now. One failing account does not stop the rest.
    pub async fn auto_archive_all(&self) -> Result<usize> {
        let ids: Vec<i64> = self.store().accounts()?.iter().map(|a| a.id).collect();
        let (mut n, mut first_err) = (0, None);
        for id in ids {
            match self.auto_archive(id).await {
                Ok(k) => n += k,
                Err(e) => {
                    tracing::warn!(error = %e, id, "automatic archiving");
                    first_err.get_or_insert(e);
                }
            }
        }
        match first_err {
            Some(e) if n == 0 => Err(e),
            _ => Ok(n),
        }
    }

    /// At the end of each sync, if enabled.
    pub(crate) async fn auto_archive_after_sync(
        &self,
        account_id: i64,
        client: &mut ImapClient,
    ) -> usize {
        if !self.settings().archive.auto {
            return 0;
        }
        let r = match self.auto_archive_candidates(account_id) {
            Ok(items) => self.archive_with(account_id, client, items).await,
            Err(e) => Err(e),
        };
        r.unwrap_or_else(|e| {
            tracing::warn!(error = %e, account_id, "automatic archiving");
            0
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn paths_by_granularity() {
        // Noon: same date in any reasonable time zone.
        let d = Utc.with_ymd_and_hms(2025, 3, 15, 12, 0, 0).unwrap();
        use ArchiveGranularity::*;
        assert_eq!(archive_path("Archive", Some("/"), Single, d), "Archive");
        assert_eq!(archive_path("Archive", Some("/"), Yearly, d), "Archive/2025");
        assert_eq!(
            archive_path("INBOX.Archive", Some("."), Monthly, d),
            "INBOX.Archive.2025.2025-03"
        );
        // Server without hierarchy: everything in the archive folder.
        assert_eq!(archive_path("Archive", None, Monthly, d), "Archive");
    }

    #[test]
    fn inside_archive() {
        assert!(inside("Archive", "Archive"));
        assert!(inside("Archive/2025", "Archive"));
        assert!(inside("INBOX.Archive.2025", "INBOX.Archive"));
        assert!(!inside("Archived", "Archive"));
    }
}
