// SPDX-License-Identifier: GPL-3.0-or-later
//! Read receipts (MDN, RFC 8098). None is ever sent unless the user says so for that message.

use crate::aliases::own;
use crate::{Error, Result, Service};
use rustlook_core::config::ReceiptPolicy;
use rustlook_core::{
    Account, Address, Folder, FolderRole, MessageSummary, NewMessage, Receipt, ReceiptAnswer,
    ReceiptRequest, Receipts,
};
use rustlook_i18n::{tr, trf};
use rustlook_mail::{receipt, smtp};
use rustlook_store::Store;
use std::time::Duration;

/// Keyword that tells other mail programs that the request is already settled (RFC 3503).
const KEYWORD: &str = "$MDNSent";
const KEYWORD_TIMEOUT: Duration = Duration::from_secs(10);

/// Notes a downloaded message if it is a read receipt. A failure does not stop the sync.
pub(crate) fn note(
    store: &Store,
    account_id: i64,
    role: Option<FolderRole>,
    id: i64,
    m: &NewMessage,
) {
    let Some(raw) = m.raw.as_deref().filter(|raw| receipt::is_receipt(raw)) else { return };
    let noted = store.mark_as_receipt(id).and_then(|()| {
        // In Sent they are ours; in Junk and Trash they are not to be trusted or wanted.
        let ignored = [FolderRole::Sent, FolderRole::Drafts, FolderRole::Junk, FolderRole::Trash];
        if role.is_some_and(|r| ignored.contains(&r)) {
            return Ok(());
        }
        let (Some(from), Some((original, kind))) = (&m.from, receipt::read(raw)) else {
            return Ok(());
        };
        store.add_receipt(account_id, &original, &Receipt { from: from.clone(), kind, at: m.date })
    });
    if let Err(e) = noted {
        tracing::warn!(message = id, error = %e, "could not note a read receipt");
    }
}

impl Service {
    /// Read receipts of a message: whether its sender asks for one or, if it is ours, whether we
    /// asked for one and which have arrived.
    pub fn receipts(&self, message_id: i64) -> Result<Receipts> {
        let (m, folder, raw) = {
            let store = self.store();
            let m = store.message(message_id)?;
            let folder = store.folder(m.folder_id)?;
            (m, folder, store.message_raw(message_id)?)
        };
        let addresses = self.sender_addresses(folder.account_id)?;
        let ours = folder.role == Some(FolderRole::Sent)
            || m.from.as_ref().is_some_and(|f| own(&addresses, &f.email).is_some());
        if !ours {
            let request = raw.and_then(|raw| self.receipt_request(&m, &folder, &raw).transpose());
            return Ok(Receipts { request: request.transpose()?, ..Default::default() });
        }
        if folder.role == Some(FolderRole::Drafts) {
            return Ok(Receipts::default());
        }
        let received = match &m.message_id {
            Some(id) => self.store().receipts(folder.account_id, id)?,
            None => Vec::new(),
        };
        let requested = raw.is_some_and(|raw| receipt::is_requested(&raw));
        Ok(Receipts { request: None, requested, received })
    }

    /// What the sender asks for, or `None` if there is nothing to decide.
    fn receipt_request(
        &self,
        m: &MessageSummary,
        folder: &Folder,
        raw: &[u8],
    ) -> Result<Option<ReceiptRequest>> {
        // In Junk, a receipt would confirm to the spammer that the address is in use. Without a
        // Message-ID, the sender could not tell which message it is about.
        let Some(id) = &m.message_id else { return Ok(None) };
        if matches!(folder.role, Some(FolderRole::Junk | FolderRole::Drafts))
            || self.settings().receipts.answer == ReceiptPolicy::Never
        {
            return Ok(None);
        }
        let to = receipt::requested_by(raw);
        if to.is_empty() {
            return Ok(None);
        }
        let store = self.store();
        let answer = store.receipt_answer(folder.account_id, id)?;
        // Settled from another program.
        if answer.is_none()
            && store.message_keywords(m.id)?.iter().any(|k| k.eq_ignore_ascii_case(KEYWORD))
        {
            return Ok(None);
        }
        let from = m.from.as_ref().map(|f| f.email.as_str()).unwrap_or_default();
        let elsewhere = to.iter().any(|a| !a.email.eq_ignore_ascii_case(from));
        Ok(Some(ReceiptRequest { to, elsewhere, answer }))
    }

    /// The user's decision about the receipt that a message asks for. It can only be taken once:
    /// with `send` the receipt goes out, and if that fails it can be tried again.
    pub async fn answer_receipt(&self, message_id: i64, send: bool) -> Result<Receipts> {
        let Some(request) = self.receipts(message_id)?.request else {
            return Err(Error::Action(tr("the message does not ask for a read receipt").into()));
        };
        let (m, folder, account) = {
            let store = self.store();
            let m = store.message(message_id)?;
            let folder = store.folder(m.folder_id)?;
            let account = store.account(folder.account_id)?;
            (m, folder, account)
        };
        let id = m.message_id.clone().unwrap_or_default();
        let answer = if send { ReceiptAnswer::Sent } else { ReceiptAnswer::Declined };
        // Noted first: two requests at once must not send two receipts.
        if !self.store().add_receipt_answer(account.id, &id, answer)? {
            return Err(Error::Action(
                tr("the read receipt of this message was already decided").into(),
            ));
        }
        if send && let Err(e) = self.send_receipt(&account, &m, &id, &request.to).await {
            self.store().delete_receipt_answer(account.id, &id)?;
            return Err(e);
        }
        let keyword = self.set_receipt_keyword(&account, &folder, &m);
        match tokio::time::timeout(KEYWORD_TIMEOUT, keyword).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!(error = %e, "could not mark the receipt as settled"),
            Err(_) => tracing::warn!("marking the receipt as settled took too long"),
        }
        self.receipts(message_id)
    }

    async fn send_receipt(
        &self,
        account: &Account,
        m: &MessageSummary,
        original_id: &str,
        to: &[Address],
    ) -> Result<()> {
        // From the address they wrote to, if it is one of ours.
        let addresses = self.sender_addresses(account.id)?;
        let written_to = m.to.iter().chain(&m.cc).find_map(|a| own(&addresses, &a.email));
        let from = written_to.cloned().unwrap_or_else(|| account.address());
        let original = self.store().message_raw(m.id)?.unwrap_or_default();
        let date = m.date.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M");
        let text = trf!(
            "Your message “{subject}”, sent to {address} on {date}, has been displayed.\n\nThis \
             does not guarantee that it has been read or understood.",
            subject = m.subject,
            address = from.email,
            date = date
        );
        let contents = receipt::Contents {
            to,
            subject: trf!("Read: {subject}", subject = m.subject),
            text,
            original_id,
            original: &original,
            user_agent: self.settings().compose.user_agent,
        };
        let message = receipt::build(&from, &contents)?;
        if account.jmap.is_some() {
            // The server chooses the identity by the sender, so the envelope has to carry one.
            self.transmit(account, &message, false).await?;
            return Ok(());
        }
        let credential = self.account_credential(account).await?;
        let tls = if self.insecure_tls {
            Some(smtp::insecure_tls_for_tests(&account.smtp.host)?)
        } else {
            None
        };
        Ok(smtp::send_receipt(&account.smtp, &credential, &message, tls).await?)
    }

    async fn set_receipt_keyword(
        &self,
        account: &Account,
        folder: &Folder,
        m: &MessageSummary,
    ) -> Result<()> {
        let mut client = self.imap_connect(account).await?;
        client.select(&folder.path).await?;
        client.store_keywords(&[m.uid], &[KEYWORD], &[]).await?;
        let _ = client.logout().await;
        Ok(())
    }
}
