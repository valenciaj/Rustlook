// SPDX-License-Identifier: GPL-3.0-or-later
//! Prepares replies and forwards with what is stored about the original message.

use crate::{Error, Result, Service};
use rustlook_core::{AttachmentData, OutgoingMessage, quote, reply};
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
    /// Reply to a message, or to everyone in it with `all`, quoting `body`. With `formatted`, it
    /// also has an HTML version where the quote keeps the original's formatting and images, if
    /// the original has any.
    pub async fn prepare_reply(
        &self,
        message_id: i64,
        body: &str,
        all: bool,
        formatted: bool,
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
        let mut message = reply::reply(&m, body, &reply_to, &own, all);
        if formatted {
            // The text is already quoted: without the formatting, the reply is still good.
            match self.formatted_original(message_id).await {
                Ok(Some((html, images))) => {
                    message.body_html = Some(reply::reply_html(&m, &html));
                    message.attachments = images;
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(error = %e, "the quote loses its formatting"),
            }
        }
        Ok(ReplyDraft { message, reply_to_checked })
    }

    /// Forward of a message with its attachments. With `formatted`, it also has an HTML version
    /// that keeps the original's formatting; the embedded images it does not show, or all of them
    /// if it is plain text, go as attachments.
    pub async fn prepare_forward(
        &self,
        message_id: i64,
        formatted: bool,
    ) -> Result<OutgoingMessage> {
        let m = self.store().message(message_id)?;
        let (text, html, mut attachments) = match self.open_protected(message_id).await? {
            Some(o) => {
                if let Some(e) = o.protection.error {
                    return Err(Error::Action(e));
                }
                let html = o.html.filter(|_| !o.protection.encrypted);
                (o.text, html, o.attachments)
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
                    let content_id = a.content_id.clone();
                    let (a, data) = self.attachment_content(a.id).await?;
                    files.push(AttachmentData {
                        filename: a.filename,
                        content_type: a.content_type,
                        content_id,
                        data,
                    });
                }
                (body.text, body.html, files)
            }
        };
        let mut out = reply::forward(&m, &text.unwrap_or_default());
        let original = match html.filter(|_| formatted) {
            Some(html) => clean(html, &attachments).await,
            None => None,
        };
        for a in &mut attachments {
            if !original.as_deref().is_some_and(|html| quote::shows(html, a)) {
                a.content_id = None;
            }
        }
        out.attachments = attachments;
        out.body_html = original.map(|html| reply::forward_html(&m, &html));
        Ok(out)
    }

    /// The HTML of a message, ready to be quoted, and the images it shows. `None` if it only has
    /// text or if it was encrypted: its HTML could hide text from other messages, to get it back
    /// decrypted in the reply.
    async fn formatted_original(
        &self,
        message_id: i64,
    ) -> Result<Option<(String, Vec<AttachmentData>)>> {
        let (html, mut images) = match self.open_protected(message_id).await? {
            Some(o) if o.protection.encrypted || o.protection.error.is_some() => return Ok(None),
            Some(o) => (o.html, o.attachments),
            None => {
                let html = self.store().message_body(message_id)?.and_then(|b| b.html);
                let list = match &html {
                    Some(_) => self.store().attachments(message_id)?,
                    None => return Ok(None),
                };
                let mut images = Vec::new();
                for a in list.into_iter().filter(|a| a.content_id.is_some()) {
                    // Embedded images are never uploaded to the storage: they are always here.
                    let (meta, Some(data)) = self.store().attachment_data(a.id)? else { continue };
                    images.push(AttachmentData {
                        filename: meta.filename,
                        content_type: meta.content_type,
                        content_id: a.content_id,
                        data,
                    });
                }
                (html, images)
            }
        };
        let Some(html) = html else { return Ok(None) };
        let Some(html) = clean(html, &images).await else { return Ok(None) };
        images.retain(|a| quote::shows(&html, a));
        Ok(Some((html, images)))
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

/// [`quote::clean`] outside the async threads: a long message takes a while.
async fn clean(html: String, attachments: &[AttachmentData]) -> Option<String> {
    let ids: Vec<String> = attachments.iter().filter_map(|a| a.content_id.clone()).collect();
    let work = move || quote::clean(&html, |id| ids.iter().any(|i| i == id));
    tokio::task::spawn_blocking(work).await.ok().flatten()
}
