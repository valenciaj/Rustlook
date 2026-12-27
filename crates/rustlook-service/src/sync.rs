// SPDX-License-Identifier: GPL-3.0-or-later
//! Incremental sync of an account's mail. It is told in IMAP terms; JMAP accounts look the same
//! from here (see `rustlook_mail::jmap`).
//!
//! Per folder: if UIDVALIDITY changes the local copy is discarded; messages
//! no longer on the server are deleted, flags are updated and new UIDs are
//! downloaded in batches.
//!
//! If the server numbers its changes (CONDSTORE), folders without changes are not even opened, and
//! in the others only what has changed since the last sync is requested.

use crate::notices::{Arrivals, MailNotice};
use crate::{Result, Service};
use rustlook_core::FolderRole;
use rustlook_mail::MailClient;
use rustlook_store::FolderSync;
use std::collections::{BTreeSet, HashMap, HashSet};

/// Messages per FETCH request.
const BATCH: usize = 50;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub folders: usize,
    pub new_messages: usize,
    pub updated_flags: usize,
    pub deleted: usize,
    /// Rule actions applied to new mail.
    pub rules_applied: usize,
    /// New messages moved to Junk.
    pub spam: usize,
    /// Auto-replies sent.
    pub auto_replies: usize,
    /// Old messages moved to the archive (automatic archiving).
    pub archived: usize,
    /// New messages to notify about, according to the settings and the notification rules.
    pub notices: Vec<MailNotice>,
}

impl SyncReport {
    /// Is there anything different here after the sync?
    pub fn changed(&self) -> bool {
        *self != Self { folders: self.folders, auto_replies: self.auto_replies, ..Self::default() }
    }
}

impl Service {
    /// Connects to the account's mail server and syncs it.
    pub async fn sync_account(&self, account_id: i64) -> Result<SyncReport> {
        self.sync_folders(account_id, None).await
    }

    /// Syncs only these folders (server paths) of the account; `None`: all of them.
    pub async fn sync_folders(
        &self,
        account_id: i64,
        only: Option<&[String]>,
    ) -> Result<SyncReport> {
        let r = self.connect_and_sync(account_id, only).await;
        self.webhook_sync_result(rustlook_store::WebhookSource::Mail(account_id), &r);
        r
    }

    async fn connect_and_sync(
        &self,
        account_id: i64,
        only: Option<&[String]>,
    ) -> Result<SyncReport> {
        let account = self.store().account(account_id)?;
        let client = self.imap_connect(&account).await?;
        self.sync_folders_with(account_id, client, only).await
    }

    /// Syncs using an already connected client (useful for tests with their own TLS).
    pub async fn sync_with(
        &self,
        account_id: i64,
        client: impl Into<MailClient>,
    ) -> Result<SyncReport> {
        self.sync_folders_with(account_id, client.into(), None).await
    }

    async fn sync_folders_with(
        &self,
        account_id: i64,
        mut client: MailClient,
        only: Option<&[String]>,
    ) -> Result<SyncReport> {
        let mut report = SyncReport::default();
        let labels_on_server = self.settings().labels.sync_to_server;
        // Otherwise a folder renamed between the listing and here would be taken for a deleted one.
        let folder_list = self.folder_list.lock().await;
        let remote = client.list_folders().await?;

        let mut keep = Vec::new();
        let mut selectable = Vec::new();
        for f in &remote {
            let id = self.store().upsert_folder(account_id, &f.path, &f.name, f.role)?;
            keep.push(id);
            if f.selectable && only.is_none_or(|o| o.contains(&f.path)) {
                selectable.push((id, f.path.clone()));
            }
        }
        self.store().delete_folders_except(account_id, &keep)?;
        drop(folder_list);
        report.folders = selectable.len();

        let inbox =
            remote.iter().find(|f| f.role == Some(FolderRole::Inbox)).map(|f| f.path.clone());
        let mut arrivals = Arrivals::default();
        for (folder_id, path) in selectable {
            let saved = self.store().folder_sync_state(folder_id)?;
            if saved.modseq.is_some() && self.up_to_date(&mut client, folder_id, &path).await? {
                continue;
            }
            let status = client.select(&path).await?;
            // Rules only touch new mail, not what was already there on the first sync.
            let apply_rules =
                inbox.as_deref() == Some(path.as_str()) && saved.uidvalidity.is_some();
            let role = remote.iter().find(|f| f.path == path).and_then(|f| f.role);
            // Nor does what a folder already had on the first sync give any notification.
            let notify = saved.uidvalidity == Some(status.uidvalidity);
            let mut arrived = Vec::new();
            if saved.uidvalidity.is_some_and(|v| v != status.uidvalidity) {
                tracing::info!(path, "UIDVALIDITY changed: discarding the local copy");
                self.store().clear_folder(folder_id)?;
            }
            self.push_pending_flags(&mut client, folder_id).await?;

            let mut remote_flags: HashMap<u32, _> = HashMap::new();
            let mut remote_keywords: HashMap<u32, BTreeSet<String>> = HashMap::new();
            let same_folder = saved.uidvalidity == Some(status.uidvalidity);
            // `None`: `remote_flags` has every message in the folder.
            let since = saved.modseq.filter(|_| same_folder && status.modseq.is_some());
            let listed = match since {
                Some(modseq) => client.changed_since(&status, modseq).await?,
                None => client.uids_flags_keywords(&status).await?,
            };
            for (uid, flags, keywords) in listed {
                remote_flags.insert(uid, flags);
                remote_keywords.insert(uid, keywords.iter().map(|k| k.to_lowercase()).collect());
            }
            let local = self.store().local_uids(folder_id)?;
            let mut local_uids = HashSet::new();
            // The changes do not say what was deleted: if the numbers do not add up, the list of
            // UIDs is requested.
            let present = match since {
                Some(_) => {
                    let here: HashSet<u32> = local.iter().map(|(_, uid, _)| *uid).collect();
                    let new = remote_flags.keys().filter(|u| !here.contains(u)).count();
                    if here.len() + new == status.exists as usize {
                        None
                    } else {
                        Some(client.uids().await?)
                    }
                }
                None => None,
            };
            {
                let store = self.store();
                let mut local_keywords = store.folder_keywords(folder_id)?;
                for (id, uid, flags) in local {
                    match remote_flags.get(&uid) {
                        // Without changes since the last sync.
                        None if since.is_some()
                            && present.as_ref().is_none_or(|p| p.contains(&uid)) =>
                        {
                            local_uids.insert(uid);
                        }
                        None => {
                            arrivals.gone(store.message_id_header(id)?);
                            store.delete_message(id)?;
                            report.deleted += 1;
                        }
                        Some(f) => {
                            if *f != flags && store.apply_remote_flags(id, *f)? {
                                report.updated_flags += 1;
                            }
                            let here = local_keywords.remove(&id).unwrap_or_default();
                            let there = remote_keywords.remove(&uid).unwrap_or_default();
                            // Local-only labels: what the server has is added, nothing is removed.
                            let merged: BTreeSet<String> = if labels_on_server {
                                there
                            } else {
                                here.union(&there).cloned().collect()
                            };
                            if merged != here {
                                let merged: Vec<String> = merged.into_iter().collect();
                                store.set_keywords(id, &merged)?;
                                report.updated_flags += 1;
                            }
                            local_uids.insert(uid);
                        }
                    }
                }
            }

            let mut new: Vec<u32> = match &present {
                Some(p) => p.iter().copied().filter(|u| !local_uids.contains(u)).collect(),
                None => remote_flags.keys().copied().filter(|u| !local_uids.contains(u)).collect(),
            };
            // Newest first, so they show up earlier in the inbox.
            new.sort_unstable_by(|a, b| b.cmp(a));
            for chunk in new.chunks(BATCH) {
                let messages = client.fetch_messages(chunk).await?;
                let mut store = self.store();
                for m in &messages {
                    let id = store.upsert_message(folder_id, m)?;
                    crate::receipts::note(&store, account_id, role, id, m);
                    arrivals.add(id, folder_id, m, notify);
                    if apply_rules {
                        arrived.push((id, m.clone()));
                    }
                }
                report.new_messages += messages.len();
            }
            if !arrived.is_empty() {
                // Spam first: that way neither the rules nor the auto-reply touch it.
                let spam = self.filter_spam(account_id, &mut client, &arrived).await?;
                report.spam += spam.len();
                arrived.retain(|(id, _)| !spam.contains(id));
            }
            if !arrived.is_empty() {
                self.webhook_received(&arrived);
                let (applied, removed) =
                    self.apply_rules(account_id, &mut client, &arrived).await?;
                report.rules_applied += applied;
                // Whatever a rule has set aside (e.g. to the Trash) is not answered.
                arrived.retain(|(id, _)| !removed.contains(id));
                self.record_answers(account_id, &arrived);
                report.auto_replies += self.auto_reply(account_id, &arrived).await?;
            }

            // What was changed here meanwhile and could not be sent has to go with the next sync.
            let pending = !self.store().folder_pending_flags(folder_id)?.is_empty();
            self.store().set_folder_sync_state(
                folder_id,
                FolderSync {
                    uidvalidity: Some(status.uidvalidity),
                    uidnext: status.uidnext,
                    modseq: status.modseq.filter(|_| !pending),
                },
            )?;
        }

        if only.is_none() {
            report.archived = self.auto_archive_after_sync(account_id, &mut client).await;
        }
        report.notices = self.mail_notices(account_id, arrivals)?;

        if let Err(e) = client.logout().await {
            tracing::debug!(error = %e, "logout");
        }
        Ok(report)
    }

    /// Is the folder the same as at the end of the last sync? Without opening it.
    async fn up_to_date(
        &self,
        client: &mut MailClient,
        folder_id: i64,
        path: &str,
    ) -> Result<bool> {
        if !client.supports_condstore().await? {
            return Ok(false);
        }
        let there = client.glance(path).await?;
        let store = self.store();
        let here = store.folder_sync_state(folder_id)?;
        Ok(there.modseq.is_some()
            && there.modseq == here.modseq
            && there.uidvalidity == here.uidvalidity
            && there.uidnext == here.uidnext
            && there.exists == store.folder_message_count(folder_id)?)
    }
}

impl Service {
    /// Applies the active rules to newly arrived messages in the inbox (already selected in
    /// `client`). Returns how many actions were done and which messages left the inbox.
    async fn apply_rules(
        &self,
        account_id: i64,
        client: &mut MailClient,
        arrived: &[(i64, rustlook_core::NewMessage)],
    ) -> Result<(usize, Vec<i64>)> {
        use rustlook_core::RuleAction;
        let (rules, trash) = {
            let store = self.store();
            let rules: Vec<_> = store
                .rules()?
                .into_iter()
                .filter(|r| r.enabled && r.rule.account_id.is_none_or(|a| a == account_id))
                .collect();
            let trash = store
                .folders(account_id)?
                .into_iter()
                .find(|f| f.role == Some(FolderRole::Trash))
                .map(|f| f.path);
            (rules, trash)
        };
        if rules.is_empty() {
            return Ok((0, Vec::new()));
        }
        let (mut done, mut removed) = (0, Vec::new());
        for (id, m) in arrived {
            let mut flags = m.flags;
            for r in rules.iter().filter(|r| r.rule.matches(m)) {
                let target = match r.rule.action {
                    RuleAction::MarkRead => {
                        flags.seen = true;
                        None
                    }
                    RuleAction::Flag => {
                        flags.flagged = true;
                        None
                    }
                    RuleAction::Move => {
                        let f = r.rule.target_folder_id.map(|f| self.store().folder(f));
                        Some(f.transpose()?.map(|f| f.path))
                    }
                    RuleAction::Label => {
                        let Some(label) = r.rule.label_id else { continue };
                        let keyword = self.store().label(label)?.keyword;
                        // On the server (if so configured), so the label travels with the message
                        // if another rule moves it.
                        if self.settings().labels.sync_to_server {
                            client.store_keywords(&[m.uid], &[keyword.as_str()], &[]).await?;
                        }
                        let store = self.store();
                        let mut kws: Vec<String> =
                            store.message_keywords(*id)?.into_iter().collect();
                        if !kws.iter().any(|k| k.eq_ignore_ascii_case(&keyword)) {
                            kws.push(keyword);
                            store.set_keywords(*id, &kws)?;
                        }
                        None
                    }
                    // Without a Trash, a rule never deletes anything permanently.
                    RuleAction::Delete => match &trash {
                        Some(t) => Some(Some(t.clone())),
                        None => {
                            tracing::warn!(regla = %r.rule.name, "no Trash: not deleting");
                            continue;
                        }
                    },
                };
                done += 1;
                if let Some(target) = target {
                    if flags != m.flags {
                        client.store_flags(m.uid, flags).await?;
                    }
                    let Some(path) = target else { continue };
                    client.move_messages(&[m.uid], &path).await?;
                    // It will appear in the destination folder on the next sync.
                    self.store().delete_message(*id)?;
                    removed.push(*id);
                    tracing::info!(regla = %r.rule.name, uid = m.uid, "rule applied");
                    flags = m.flags;
                    break;
                }
                tracing::info!(regla = %r.rule.name, uid = m.uid, "rule applied");
            }
            if flags != m.flags {
                client.store_flags(m.uid, flags).await?;
                self.store().set_flags(*id, flags)?;
            }
        }
        Ok((done, removed))
    }
}
