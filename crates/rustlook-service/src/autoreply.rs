// SPDX-License-Identifier: GPL-3.0-or-later
//! Auto-reply (holidays), following the precautions of RFC 3834: it does not answer lists,
//! automatic messages or "noreply" addresses, only replies if the account is in To/Cc, and at
//! most once every 4 days per sender.

use crate::{Result, Service, aliases};
use rustlook_core::{Address, NewMessage, OutgoingMessage};
use rustlook_mail::{parse, smtp};

impl Service {
    /// Answers newly arrived messages if the account has it enabled. Returns how many replies
    /// were sent. A send failure does not stop the sync.
    pub(crate) async fn auto_reply(
        &self,
        account_id: i64,
        arrived: &[(i64, NewMessage)],
    ) -> Result<usize> {
        let (cfg, account) = {
            let store = self.store();
            (store.autoreply(account_id)?, store.account(account_id)?)
        };
        // On Google and Microsoft the server sends the reply (see `cloud`).
        if matches!(account.auth, rustlook_core::AuthMethod::OAuth { .. }) {
            return Ok(0);
        }
        if !cfg.enabled || cfg.until.is_some_and(|u| chrono::Local::now().date_naive() > u) {
            return Ok(0);
        }
        let own = self.sender_addresses(account_id)?;
        let repeat_after = chrono::Duration::days(self.settings().autoreply.repeat_days.into());
        let mut sent = 0;
        for (_, m) in arrived {
            let Some(to) = &m.from else { continue };
            let Some(written_to) = should_answer(to, m, &own) else { continue };
            let email = to.email.to_lowercase();
            let last = self.store().autoreply_last_sent(account_id, &email)?;
            let recent = last
                .and_then(|l| chrono::DateTime::parse_from_rfc3339(&l).ok())
                .is_some_and(|l| chrono::Utc::now() - l.to_utc() < repeat_after);
            if recent {
                continue;
            }
            let out = OutgoingMessage {
                to: vec![to.clone()],
                subject: if cfg.subject.trim().is_empty() {
                    format!("Re: {}", m.subject)
                } else {
                    cfg.subject.clone()
                },
                body_text: cfg.body.clone(),
                in_reply_to: m.message_id.clone(),
                references: m.message_id.clone().into_iter().collect(),
                // From the address they wrote to.
                from: Some(written_to.email.clone()),
                ..Default::default()
            };
            match self.send_auto_reply(&account, &out).await {
                Ok(()) => {
                    self.store().log_autoreply(
                        account_id,
                        &email,
                        &chrono::Utc::now().to_rfc3339(),
                    )?;
                    tracing::info!(to = %email, "auto-reply sent");
                    sent += 1;
                }
                Err(e) => {
                    tracing::warn!(error = %e, to = %email, "could not send the auto-reply")
                }
            }
        }
        Ok(sent)
    }

    async fn send_auto_reply(
        &self,
        account: &rustlook_core::Account,
        out: &OutgoingMessage,
    ) -> Result<()> {
        let from = self.sender(account, out.from.as_deref())?;
        let message = smtp::build_auto_reply(&from, out)?;
        let credential = self.account_credential(account).await?;
        let tls = if self.insecure_tls {
            Some(smtp::insecure_tls_for_tests(&account.smtp.host)?)
        } else {
            None
        };
        smtp::send(&account.smtp, &credential, &message, tls).await?;
        Ok(())
    }
}

/// Can this sender be answered without risking loops or bothering lists? If so, returns which of
/// our addresses they wrote to.
fn should_answer<'a>(from: &Address, m: &NewMessage, own: &'a [Address]) -> Option<&'a Address> {
    let email = from.email.to_lowercase();
    let local = email.split('@').next().unwrap_or_default();
    let robot =
        ["noreply", "no-reply", "donotreply", "do-not-reply", "mailer-daemon", "postmaster"];
    if aliases::own(own, &email).is_some() || robot.iter().any(|r| local.contains(r)) {
        return None;
    }
    // Only if they wrote to us directly (not via Bcc or a list).
    let written_to = m.to.iter().chain(&m.cc).find_map(|a| aliases::own(own, &a.email))?;
    // Without the raw message the headers cannot be checked: better not to answer.
    m.raw.as_deref().is_some_and(|raw| !parse::is_automated(raw)).then_some(written_to)
}
