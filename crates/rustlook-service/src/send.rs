// SPDX-License-Identifier: GPL-3.0-or-later
//! Sending mail and keeping a copy in Sent.

use crate::{Result, Service};
use rustlook_core::{FolderRole, OutgoingMessage};
use rustlook_mail::{MailClient, smtp};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendReport {
    pub message_id: Option<String>,
    /// `false` if there is no Sent folder or the copy failed (the message was sent).
    pub saved_to_sent: bool,
}

impl Service {
    /// Sends a message from the account and stores a copy in its Sent folder.
    pub async fn send_message(&self, account_id: i64, out: &OutgoingMessage) -> Result<SendReport> {
        out.validate()?;
        // The days a link lasts count from now, not from when it was written.
        let out = &self.refresh_links(out).await?;
        let account = self.store().account(account_id)?;
        let from = self.sender(&account, out.from.as_deref())?;
        let mut message = if out.security.is_plain() {
            smtp::build(&from, out)?
        } else {
            self.build_secure(&account, &from, out).await?
        };
        if self.settings().compose.user_agent {
            smtp::add_user_agent(&mut message);
        }
        self.deliver(&account, &message, out.in_reply_to.as_deref()).await
    }

    /// Sends a message that is already built, marks `in_reply_to` as answered and stores a copy
    /// in Sent.
    pub(crate) async fn deliver(
        &self,
        account: &rustlook_core::Account,
        message: &smtp::Message,
        in_reply_to: Option<&str>,
    ) -> Result<SendReport> {
        let account_id = account.id;
        let raw = message.formatted();
        let saved = self.transmit(account, message, true).await?;
        self.webhook_sent(account_id, &raw);
        let message_id = message.headers().get_raw("Message-ID").map(str::to_string);

        // Mark the original as answered, if we have it.
        if let Some(orig) = in_reply_to {
            let found = self.store().find_by_message_id(account_id, orig)?;
            for (id, flags) in found {
                let flags = rustlook_core::Flags { answered: true, ..flags };
                if let Err(e) = self.set_message_flags(id, flags).await {
                    tracing::warn!(error = %e, "could not mark as answered");
                }
            }
        }

        if let Some(saved_to_sent) = saved {
            return Ok(SendReport { message_id, saved_to_sent });
        }
        let sent = self
            .store()
            .folders(account_id)?
            .into_iter()
            .find(|f| f.role == Some(FolderRole::Sent));
        let saved_to_sent = match sent {
            None => false,
            Some(folder) => match self.append_raw(account, &folder.path, &raw).await {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!(error = %e, "sent, but could not be saved in Sent");
                    false
                }
            },
        };
        Ok(SendReport { message_id, saved_to_sent })
    }

    /// Hands the message over to the server that sends it, by SMTP or JMAP. With JMAP the server
    /// keeps the copy in Sent, if `keep`: returns whether it did. With SMTP, `None`.
    pub(crate) async fn transmit(
        &self,
        account: &rustlook_core::Account,
        message: &smtp::Message,
        keep: bool,
    ) -> Result<Option<bool>> {
        if account.jmap.is_some() {
            let MailClient::Jmap(mut client) = self.imap_connect(account).await? else {
                unreachable!("an account with a JMAP server connects to it")
            };
            return Ok(Some(client.send(message, keep).await?));
        }
        let credential = self.account_credential(account).await?;
        let tls = if self.insecure_tls {
            Some(smtp::insecure_tls_for_tests(&account.smtp.host)?)
        } else {
            None
        };
        smtp::send(&account.smtp, &credential, message, tls).await?;
        Ok(None)
    }

    async fn append_raw(
        &self,
        account: &rustlook_core::Account,
        path: &str,
        raw: &[u8],
    ) -> Result<()> {
        let mut client = self.imap_connect(account).await?;
        client.append(path, Some("(\\Seen)"), raw).await?;
        let _ = client.logout().await;
        Ok(())
    }
}
