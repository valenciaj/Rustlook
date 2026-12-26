// SPDX-License-Identifier: GPL-3.0-or-later
//! Prepares replies and forwards with what is stored about the original message.

use crate::{Error, Result, Service};
use rustlook_core::{AttachmentData, OutgoingMessage, reply};
use rustlook_i18n::tr;
use std::time::Duration;

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10);

/// A reply ready to edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyDraft {
    pub message: OutgoingMessage,
    /// `false` if the original could not be read to see whether it asks for replies at another
    /// address (Reply-To): the draft is for the sender.
    pub reply_to_checked: bool,
}

impl Service {
    /// Reply to a message, or to everyone in it with `all`, quoting `body`.
    pub async fn prepare_reply(
        &self,
        message_id: i64,
        body: &str,
        all: bool,
    ) -> Result<ReplyDraft> {
        let m = self.store().message(message_id)?;
        let own = self.own_addresses()?;
        let (reply_to, reply_to_checked) = match self.message_source(message_id).await {
            Ok(Some(raw)) => (rustlook_mail::parse::reply_to(&raw), true),
            Ok(None) => (Vec::new(), false),
            Err(e) => {
                tracing::warn!(error = %e, "could not read the original's Reply-To");
                (Vec::new(), false)
            }
        };
        let message = reply::reply(&m, body, &reply_to, &own, all);
        Ok(ReplyDraft { message, reply_to_checked })
    }

    /// Forward of a message with its attachments. Embedded images go as attachments, because the
    /// forward is plain text.
    pub async fn prepare_forward(&self, message_id: i64) -> Result<OutgoingMessage> {
        let m = self.store().message(message_id)?;
        let (body, attachments) = match self.open_protected(message_id).await? {
            Some(o) => {
                if let Some(e) = o.protection.error {
                    return Err(Error::Action(e));
                }
                (o.text, o.attachments)
            }
            None => {
                let body = self.store().message_body(message_id)?;
                let Some(body) = body else {
                    return Err(Error::Action(
                        tr("the message has not been downloaded yet").into(),
                    ));
                };
                let list = self.store().attachments(message_id)?;
                let mut files = Vec::with_capacity(list.len());
                for a in list {
                    let (a, data) = self.attachment_content(a.id).await?;
                    files.push(AttachmentData {
                        filename: a.filename,
                        content_type: a.content_type,
                        content_id: None,
                        data,
                    });
                }
                (body.text, files)
            }
        };
        let mut out = reply::forward(&m, &body.unwrap_or_default());
        out.attachments =
            attachments.into_iter().map(|a| AttachmentData { content_id: None, ..a }).collect();
        Ok(out)
    }

    /// The user's own addresses, with the aliases, left out when replying to all.
    pub(crate) fn own_addresses(&self) -> Result<Vec<String>> {
        let accounts = self.store().accounts()?;
        let mut own = Vec::new();
        for a in accounts {
            own.extend(self.sender_addresses(a.id)?.into_iter().map(|a| a.email));
        }
        Ok(own)
    }

    /// The raw message: from this computer or, if its copy was removed after uploading the
    /// attachments to the storage, from the mail server.
    pub async fn message_source(&self, message_id: i64) -> Result<Option<Vec<u8>>> {
        let (account, path, uid) = {
            let store = self.store();
            if let Some(raw) = store.message_raw(message_id)? {
                return Ok(Some(raw));
            }
            let m = store.message(message_id)?;
            let f = store.folder(m.folder_id)?;
            (store.account(f.account_id)?, f.path, m.uid)
        };
        let download = async {
            let mut client = self.imap_connect(&account).await?;
            client.select(&path).await?;
            let messages = client.fetch_messages(&[uid]).await?;
            let _ = client.logout().await;
            Ok(messages.into_iter().find_map(|m| m.raw))
        };
        // Someone is waiting to write: without a connection, better to go on.
        tokio::time::timeout(DOWNLOAD_TIMEOUT, download).await.unwrap_or(Ok(None))
    }
}
