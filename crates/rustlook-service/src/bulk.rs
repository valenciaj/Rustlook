// SPDX-License-Identifier: GPL-3.0-or-later
//! The same action on many messages, with a single connection per account. As in `actions.rs`,
//! first on the server and then locally.

use crate::{Error, Result, Service};
use chrono::{DateTime, Utc};
use rustlook_core::{Flags, Folder, FolderRole, Label};
use rustlook_i18n::{tr, trf};
use rustlook_mail::MailClient;
use rustlook_mail::imap::SystemFlag;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Messages per IMAP command, so that the UID list is never too long.
pub(crate) const CHUNK: usize = 200;

/// What to do with the messages. They are final states, not toggles: with a mixed selection a
/// toggle would leave it just as mixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BulkAction {
    Archive,
    /// To the Trash, or permanently if they are already there (or there is no Trash).
    Delete,
    Spam,
    NotSpam,
    Move {
        folder_id: i64,
    },
    Read,
    Unread,
    Star,
    Unstar,
    AddLabel {
        label_id: i64,
    },
    RemoveLabel {
        label_id: i64,
    },
    ClearLabels,
    /// Hides them until then (see `snooze.rs`).
    Snooze {
        until: DateTime<Utc>,
    },
    Unsnooze,
}

/// How it went. A failure in one account or folder does not stop the rest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BulkReport {
    pub done: usize,
    pub failed: usize,
    /// Reasons, without repetitions.
    pub errors: Vec<String>,
}

impl BulkReport {
    pub(crate) fn fail(&mut self, n: usize, reason: String) {
        self.failed += n;
        if n > 0 && !self.errors.contains(&reason) {
            self.errors.push(reason);
        }
    }

    /// "3 of 5 messages failed: reason", or `None` if nothing failed.
    pub fn failure(&self) -> Option<String> {
        (self.failed > 0).then(|| {
            trf!(
                "{failed} of {total} messages failed: {reason}",
                failed = self.failed,
                total = self.failed + self.done,
                reason = self.errors.join("; ")
            )
        })
    }
}

#[derive(Clone)]
struct Item {
    id: i64,
    uid: u32,
    folder: Folder,
    flags: Flags,
}

/// What a group of messages from one folder needs on the server.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    MoveTo(String),
    Expunge,
    Flag(SystemFlag, bool),
    Labels,
    /// Already as requested.
    Nothing,
}

/// What the spam filter learns when a message goes from one folder to another.
pub(crate) fn lesson(src: Option<FolderRole>, dst: Option<FolderRole>) -> Option<bool> {
    match (src, dst) {
        (Some(FolderRole::Junk), Some(FolderRole::Junk | FolderRole::Trash)) => None,
        (_, Some(FolderRole::Junk)) => Some(true),
        (Some(FolderRole::Junk), _) => Some(false),
        _ => None,
    }
}

impl Service {
    /// How many of these messages [`BulkAction::Delete`] would delete for good.
    pub fn count_deleted_forever(&self, ids: &[i64]) -> Result<usize> {
        let store = self.store();
        let mut trash: BTreeMap<i64, Option<i64>> = BTreeMap::new();
        let mut n = 0;
        for id in ids {
            let folder = store.folder(store.message(*id)?.folder_id)?;
            let trash = match trash.get(&folder.account_id) {
                Some(t) => *t,
                None => {
                    let t = with_role(&store.folders(folder.account_id)?, FolderRole::Trash)
                        .map(|f| f.id);
                    trash.insert(folder.account_id, t);
                    t
                }
            };
            n += usize::from(trash.is_none_or(|t| t == folder.id));
        }
        Ok(n)
    }

    /// Applies the action to all the messages, possibly from several accounts. It only returns an
    /// error, without touching anything, if the request makes no sense (unknown folder or label,
    /// or a folder of another account).
    pub async fn bulk(&self, ids: &[i64], action: BulkAction) -> Result<BulkReport> {
        match action {
            BulkAction::Snooze { until } => return self.snooze_messages(ids, Some(until)),
            BulkAction::Unsnooze => return self.snooze_messages(ids, None),
            _ => {}
        }
        let mut report = BulkReport::default();
        let mut accounts: BTreeMap<i64, Vec<Item>> = BTreeMap::new();
        {
            let store = self.store();
            let target = match action {
                BulkAction::Move { folder_id } => Some(store.folder(folder_id)?),
                BulkAction::AddLabel { label_id } | BulkAction::RemoveLabel { label_id } => {
                    store.label(label_id)?;
                    None
                }
                _ => None,
            };
            let mut seen = HashSet::new();
            for &id in ids.iter().filter(|id| seen.insert(**id)) {
                let m = match store.message(id) {
                    Ok(m) => m,
                    // Moved or deleted meanwhile, e.g. from another device.
                    Err(rustlook_store::Error::NotFound) => {
                        report.fail(1, tr("the message is no longer there").into());
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                let folder = store.folder(m.folder_id)?;
                if target.as_ref().is_some_and(|t| t.account_id != folder.account_id) {
                    return Err(Error::Invalid(rustlook_core::Error::Invalid(
                        tr("the destination folder belongs to another account").into(),
                    )));
                }
                accounts.entry(folder.account_id).or_default().push(Item {
                    id,
                    uid: m.uid,
                    folder,
                    flags: m.flags,
                });
            }
        }
        for (account_id, items) in accounts {
            if action == BulkAction::Archive {
                self.bulk_archive(&items, &mut report).await;
            } else {
                let total = items.len();
                let before = report.done + report.failed;
                if let Err(e) = self.bulk_account(account_id, items, action, &mut report).await {
                    let counted = report.done + report.failed - before;
                    report.fail(total - counted, e.to_string());
                }
            }
        }
        Ok(report)
    }

    async fn bulk_archive(&self, items: &[Item], report: &mut BulkReport) {
        let ids: Vec<i64> = items.iter().map(|i| i.id).collect();
        match self.archive_messages(&ids).await {
            Ok(_) => report.done += ids.len(),
            Err(e) => {
                // Those archived before the failure are no longer in the database.
                let store = self.store();
                let left = ids.iter().filter(|id| store.message(**id).is_ok()).count();
                report.done += ids.len() - left;
                report.fail(left, e.to_string());
            }
        }
    }

    /// Everything that is not archiving, for the messages of one account.
    async fn bulk_account(
        &self,
        account_id: i64,
        items: Vec<Item>,
        action: BulkAction,
        report: &mut BulkReport,
    ) -> Result<()> {
        let (account, folders, labels) = {
            let store = self.store();
            (store.account(account_id)?, store.folders(account_id)?, store.labels()?)
        };
        let on_server =
            |step: &Step| *step != Step::Labels || self.settings().labels.sync_to_server;
        let mut groups: BTreeMap<(String, Step), Vec<Item>> = BTreeMap::new();
        for item in items {
            let step = step(&item, action, &folders)?;
            groups.entry((item.folder.path.clone(), step)).or_default().push(item);
        }
        let mut client: Option<MailClient> = None;
        for ((path, step), items) in groups {
            if step == Step::Nothing {
                self.bulk_learn(&items, action, None);
                report.done += items.len();
                continue;
            }
            if on_server(&step) && client.is_none() {
                client = Some(self.imap_connect(&account).await?);
            }
            let mut pending = items.len();
            let r = self
                .bulk_group(client.as_mut(), &path, &step, &items, action, &labels, |n| {
                    pending -= n;
                })
                .await;
            report.done += items.len() - pending;
            if let Err(e) = r {
                report.fail(pending, e.to_string());
            }
        }
        if let Some(c) = client {
            let _ = c.logout().await;
        }
        Ok(())
    }

    /// Messages of one folder that need the same thing. `done` receives how many are finished.
    #[allow(clippy::too_many_arguments)]
    async fn bulk_group(
        &self,
        client: Option<&mut MailClient>,
        path: &str,
        step: &Step,
        items: &[Item],
        action: BulkAction,
        labels: &[Label],
        mut done: impl FnMut(usize),
    ) -> Result<()> {
        let Some(client) = client else {
            // Labels that stay on this computer.
            for i in items {
                self.bulk_store_labels(i.id, action, labels)?;
                done(1);
            }
            return Ok(());
        };
        client.select(path).await?;
        for chunk in items.chunks(CHUNK) {
            let uids: Vec<u32> = chunk.iter().map(|i| i.uid).collect();
            match step {
                Step::MoveTo(target) => {
                    // Before moving: afterwards the local copy is gone.
                    self.bulk_learn(chunk, action, Some(target));
                    for i in chunk {
                        self.no_notice(i.id)?;
                    }
                    client.move_messages(&uids, target).await?;
                }
                Step::Expunge => client.delete_messages(&uids).await?,
                Step::Flag(flag, on) => client.store_flag(&uids, *flag, *on).await?,
                Step::Labels => {
                    let (add, remove) = label_changes(action, labels);
                    let add: Vec<&str> = add.iter().map(String::as_str).collect();
                    let remove: Vec<&str> = remove.iter().map(String::as_str).collect();
                    client.store_keywords(&uids, &add, &remove).await?;
                }
                Step::Nothing => {}
            }
            for i in chunk {
                let r = match step {
                    // The copy in the destination will arrive with the next sync (new UID).
                    Step::MoveTo(_) | Step::Expunge => self.store().delete_message(i.id),
                    Step::Flag(flag, on) => {
                        let mut flags = i.flags;
                        match flag {
                            SystemFlag::Seen => flags.seen = *on,
                            SystemFlag::Flagged => flags.flagged = *on,
                        }
                        self.store().change_flags(i.id, flags, true)
                    }
                    Step::Labels => self.bulk_store_labels(i.id, action, labels),
                    Step::Nothing => Ok(()),
                };
                match r {
                    // A sync noticed the change before we did.
                    Ok(()) | Err(rustlook_store::Error::NotFound) => done(1),
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(())
    }

    fn bulk_store_labels(
        &self,
        id: i64,
        action: BulkAction,
        labels: &[Label],
    ) -> rustlook_store::Result<()> {
        let (add, remove) = label_changes(action, labels);
        let store = self.store();
        let mut keywords: BTreeSet<String> = store.message_keywords(id)?;
        keywords.retain(|k| !remove.contains(k));
        keywords.extend(add);
        store.set_keywords(id, &keywords.into_iter().collect::<Vec<_>>())
    }

    /// Teaches the spam filter, as when moving or marking a single message.
    fn bulk_learn(&self, items: &[Item], action: BulkAction, target: Option<&str>) {
        for i in items {
            let is_spam = match action {
                BulkAction::Spam => Some(true),
                BulkAction::NotSpam => Some(false),
                _ => {
                    let role = target.and_then(|path| {
                        let folders = self.store().folders(i.folder.account_id).ok()?;
                        folders.into_iter().find(|f| f.path == path)?.role
                    });
                    target.and_then(|_| lesson(i.folder.role, role))
                }
            };
            if let Some(is_spam) = is_spam
                && let Err(e) = self.train_spam(i.id, is_spam)
            {
                tracing::warn!(error = %e, "the spam filter could not learn");
            }
        }
    }
}

fn with_role(folders: &[Folder], role: FolderRole) -> Option<&Folder> {
    folders.iter().find(|f| f.role == Some(role))
}

fn step(item: &Item, action: BulkAction, folders: &[Folder]) -> Result<Step> {
    let move_to = |f: Option<&Folder>| match f {
        Some(f) if f.id != item.folder.id => Step::MoveTo(f.path.clone()),
        _ => Step::Nothing,
    };
    let flag = |flag, current: bool, on: bool| {
        if current == on { Step::Nothing } else { Step::Flag(flag, on) }
    };
    Ok(match action {
        // `bulk` handles these separately.
        BulkAction::Archive | BulkAction::Snooze { .. } | BulkAction::Unsnooze => Step::Nothing,
        BulkAction::Delete => match with_role(folders, FolderRole::Trash) {
            Some(t) if t.id != item.folder.id => Step::MoveTo(t.path.clone()),
            _ => Step::Expunge,
        },
        BulkAction::Spam => {
            let junk = with_role(folders, FolderRole::Junk);
            move_to(Some(
                junk.ok_or_else(|| Error::Action(tr("the account has no junk folder").into()))?,
            ))
        }
        BulkAction::NotSpam if item.folder.role == Some(FolderRole::Junk) => {
            move_to(with_role(folders, FolderRole::Inbox))
        }
        BulkAction::NotSpam => Step::Nothing,
        BulkAction::Move { folder_id } => move_to(folders.iter().find(|f| f.id == folder_id)),
        BulkAction::Read => flag(SystemFlag::Seen, item.flags.seen, true),
        BulkAction::Unread => flag(SystemFlag::Seen, item.flags.seen, false),
        BulkAction::Star => flag(SystemFlag::Flagged, item.flags.flagged, true),
        BulkAction::Unstar => flag(SystemFlag::Flagged, item.flags.flagged, false),
        BulkAction::AddLabel { .. } | BulkAction::RemoveLabel { .. } | BulkAction::ClearLabels => {
            Step::Labels
        }
    })
}

/// Keywords to add and to remove. Those that are not known labels are left alone.
fn label_changes(action: BulkAction, labels: &[Label]) -> (Vec<String>, Vec<String>) {
    let keywords = |only: Option<i64>| -> Vec<String> {
        let wanted = labels.iter().filter(|l| only.is_none_or(|id| l.id == id));
        wanted.map(|l| l.keyword.to_lowercase()).collect()
    };
    match action {
        BulkAction::AddLabel { label_id } => (keywords(Some(label_id)), Vec::new()),
        BulkAction::RemoveLabel { label_id } => (Vec::new(), keywords(Some(label_id))),
        BulkAction::ClearLabels => (Vec::new(), keywords(None)),
        _ => (Vec::new(), Vec::new()),
    }
}
