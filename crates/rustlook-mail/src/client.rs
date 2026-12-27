// SPDX-License-Identifier: GPL-3.0-or-later
//! Connection to an account's mail, whichever protocol it speaks. Each function does what its
//! namesake in [`ImapClient`] says.

use crate::Result;
use crate::imap::{FolderGlance, FolderStatus, ImapClient, RemoteFolder, SystemFlag};
use crate::jmap::JmapClient;
use rustlook_core::{Flags, NewMessage};
use std::collections::HashSet;

pub enum MailClient {
    Imap(Box<ImapClient>),
    Jmap(Box<JmapClient>),
}

impl From<ImapClient> for MailClient {
    fn from(c: ImapClient) -> Self {
        Self::Imap(Box::new(c))
    }
}

impl From<JmapClient> for MailClient {
    fn from(c: JmapClient) -> Self {
        Self::Jmap(Box::new(c))
    }
}

/// The same call on either of them.
macro_rules! either {
    ($self:ident, $c:ident => $call:expr) => {
        match $self {
            MailClient::Imap($c) => $call.await,
            MailClient::Jmap($c) => $call.await,
        }
    };
}

impl MailClient {
    pub async fn list_folders(&mut self) -> Result<Vec<RemoteFolder>> {
        either!(self, c => c.list_folders())
    }

    pub async fn delimiter(&mut self) -> Result<String> {
        match self {
            Self::Imap(c) => c.delimiter().await,
            Self::Jmap(c) => Ok(c.delimiter()),
        }
    }

    pub async fn select(&mut self, path: &str) -> Result<FolderStatus> {
        either!(self, c => c.select(path))
    }

    /// Does the server number the changes of the mail?
    pub async fn supports_condstore(&mut self) -> Result<bool> {
        match self {
            Self::Imap(c) => c.supports_condstore().await,
            Self::Jmap(_) => Ok(true),
        }
    }

    pub async fn glance(&mut self, path: &str) -> Result<FolderGlance> {
        either!(self, c => c.glance(path))
    }

    pub async fn uids_and_flags(&mut self, status: &FolderStatus) -> Result<Vec<(u32, Flags)>> {
        let all = self.uids_flags_keywords(status).await?;
        Ok(all.into_iter().map(|(uid, flags, _)| (uid, flags)).collect())
    }

    pub async fn uids_flags_keywords(
        &mut self,
        status: &FolderStatus,
    ) -> Result<Vec<(u32, Flags, Vec<String>)>> {
        either!(self, c => c.uids_flags_keywords(status))
    }

    pub async fn changed_since(
        &mut self,
        status: &FolderStatus,
        modseq: u64,
    ) -> Result<Vec<(u32, Flags, Vec<String>)>> {
        either!(self, c => c.changed_since(status, modseq))
    }

    pub async fn uids(&mut self) -> Result<HashSet<u32>> {
        either!(self, c => c.uids())
    }

    /// UID and subject of every message in the selected folder.
    pub async fn subjects(&mut self, status: &FolderStatus) -> Result<Vec<(u32, String)>> {
        either!(self, c => c.subjects(status))
    }

    /// Is it Gmail? There, deleting a message from a folder leaves it in All Mail.
    pub async fn is_gmail(&mut self) -> Result<bool> {
        match self {
            Self::Imap(c) => c.is_gmail().await,
            Self::Jmap(_) => Ok(false),
        }
    }

    pub async fn fetch_messages(&mut self, uids: &[u32]) -> Result<Vec<NewMessage>> {
        either!(self, c => c.fetch_messages(uids))
    }

    pub async fn find_by_message_id(&mut self, message_id: &str) -> Result<Vec<u32>> {
        either!(self, c => c.find_by_message_id(message_id))
    }

    pub async fn store_keywords(
        &mut self,
        uids: &[u32],
        add: &[&str],
        remove: &[&str],
    ) -> Result<()> {
        either!(self, c => c.store_keywords(uids, add, remove))
    }

    pub async fn store_flags(&mut self, uid: u32, flags: Flags) -> Result<()> {
        either!(self, c => c.store_flags(uid, flags))
    }

    pub async fn change_flags(&mut self, uid: u32, before: Flags, now: Flags) -> Result<()> {
        either!(self, c => c.change_flags(uid, before, now))
    }

    pub async fn store_flag(&mut self, uids: &[u32], flag: SystemFlag, on: bool) -> Result<()> {
        either!(self, c => c.store_flag(uids, flag, on))
    }

    pub async fn move_messages(&mut self, uids: &[u32], target: &str) -> Result<()> {
        either!(self, c => c.move_messages(uids, target))
    }

    pub async fn delete_messages(&mut self, uids: &[u32]) -> Result<()> {
        either!(self, c => c.delete_messages(uids))
    }

    pub async fn append(&mut self, path: &str, flags: Option<&str>, raw: &[u8]) -> Result<()> {
        self.append_dated(path, flags, None, raw).await
    }

    pub async fn append_dated(
        &mut self,
        path: &str,
        flags: Option<&str>,
        date: Option<chrono::DateTime<chrono::FixedOffset>>,
        raw: &[u8],
    ) -> Result<()> {
        match self {
            Self::Imap(c) => c.append_dated(path, flags, date, raw).await,
            Self::Jmap(c) => c.append(path, flags, date, raw).await,
        }
    }

    pub async fn create_folder(&mut self, path: &str) -> Result<()> {
        either!(self, c => c.create_folder(path))
    }

    pub async fn rename_folder(&mut self, from: &str, to: &str) -> Result<()> {
        either!(self, c => c.rename_folder(from, to))
    }

    pub async fn delete_folder(&mut self, path: &str) -> Result<()> {
        either!(self, c => c.delete_folder(path))
    }

    pub async fn subscribe(&mut self, path: &str) -> Result<()> {
        match self {
            Self::Imap(c) => c.subscribe(path).await,
            Self::Jmap(c) => c.set_subscribed(path, true).await,
        }
    }

    pub async fn unsubscribe(&mut self, path: &str) -> Result<()> {
        match self {
            Self::Imap(c) => c.unsubscribe(path).await,
            Self::Jmap(c) => c.set_subscribed(path, false).await,
        }
    }

    pub async fn logout(self) -> Result<()> {
        match self {
            Self::Imap(c) => c.logout().await,
            // Each request stands on its own: there is nothing to close.
            Self::Jmap(_) => Ok(()),
        }
    }
}
