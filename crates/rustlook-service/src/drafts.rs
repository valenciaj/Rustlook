// SPDX-License-Identifier: GPL-3.0-or-later
//! Drafts in the server's Drafts folder.
//!
//! Each draft has a fixed Message-ID (`draft_id`). Saving again appends the new
//! version and deletes the previous one, so content is never lost.

use crate::{Error, Result, Service};
use rustlook_core::{Account, Folder, FolderRole, OutgoingMessage};
use rustlook_i18n::tr;
use rustlook_mail::smtp;

impl Service {
    /// Saves (or updates) a draft and returns its `draft_id`.
    pub async fn save_draft(
        &self,
        account_id: i64,
        out: &OutgoingMessage,
        draft_id: Option<&str>,
    ) -> Result<String> {
        let (account, drafts) = self.drafts_folder(account_id)?;
        // A draft is saved even if its alias no longer exists.
        let from = self.sender(&account, out.from.as_deref()).unwrap_or_else(|_| account.address());
        let id = draft_id.map(str::to_string).unwrap_or_else(|| smtp::new_message_id(&from));
        let raw = smtp::build_draft(&from, out, &id)?.formatted();

        let mut client = self.imap_connect(&account).await?;
        client.select(&drafts.path).await?;
        let old = client.find_by_message_id(&id).await?;
        client.append(&drafts.path, Some("(\\Draft \\Seen)"), &raw).await?;
        client.delete_messages(&old).await?;
        let _ = client.logout().await;

        self.forget_local(account_id, &drafts, &id)?;
        Ok(id)
    }

    /// Deletes the draft (after sending or discarding it).
    pub async fn discard_draft(&self, account_id: i64, draft_id: &str) -> Result<()> {
        let (account, drafts) = self.drafts_folder(account_id)?;
        let mut client = self.imap_connect(&account).await?;
        client.select(&drafts.path).await?;
        let uids = client.find_by_message_id(draft_id).await?;
        client.delete_messages(&uids).await?;
        let _ = client.logout().await;
        self.forget_local(account_id, &drafts, draft_id)
    }

    /// Rebuilds a saved draft to keep editing it. Returns the message and its `draft_id` (if it
    /// has a Message-ID).
    pub fn open_draft(&self, message_id: i64) -> Result<(OutgoingMessage, Option<String>)> {
        let account_id = {
            let store = self.store();
            store.folder(store.message(message_id)?.folder_id)?.account_id
        };
        let addresses = self.sender_addresses(account_id)?;
        let store = self.store();
        let m = store.message(message_id)?;
        let raw = store.message_raw(message_id)?;
        let body = store.message_body(message_id)?;
        let (body_text, body_html) = body.map(|b| (b.text, b.html)).unwrap_or_default();
        let from = m.from.and_then(|f| crate::aliases::own(&addresses, &f.email).cloned());
        let mut attachments = Vec::new();
        for a in store.attachments(message_id)? {
            let (meta, data) = store.attachment_data(a.id)?;
            // Drafts are never uploaded, so their content is always here.
            let data = data.ok_or(rustlook_store::Error::NotFound)?;
            attachments.push(rustlook_core::AttachmentData {
                filename: meta.filename,
                content_type: meta.content_type,
                content_id: a.content_id,
                data,
            });
        }
        let out = OutgoingMessage {
            to: m.to,
            cc: m.cc,
            subject: m.subject,
            body_text: body_text.unwrap_or_default(),
            body_html,
            attachments,
            from: from.map(|f| f.email),
            request_receipt: raw.is_some_and(|r| rustlook_mail::receipt::is_requested(&r)),
            ..Default::default()
        };
        Ok((out, m.message_id))
    }

    fn drafts_folder(&self, account_id: i64) -> Result<(Account, Folder)> {
        let store = self.store();
        let account = store.account(account_id)?;
        let drafts = store
            .folders(account_id)?
            .into_iter()
            .find(|f| f.role == Some(FolderRole::Drafts))
            .ok_or_else(|| {
                Error::Invalid(rustlook_core::Error::Invalid(
                    tr("the account has no drafts folder (sync first)").into(),
                ))
            })?;
        Ok((account, drafts))
    }

    /// Removes the old versions from the local copy; the new one arrives on sync.
    fn forget_local(&self, account_id: i64, drafts: &Folder, draft_id: &str) -> Result<()> {
        let store = self.store();
        for (id, _) in store.find_by_message_id(account_id, draft_id)? {
            if store.message(id)?.folder_id == drafts.id {
                store.delete_message(id)?;
            }
        }
        Ok(())
    }
}
