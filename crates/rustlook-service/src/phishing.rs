// SPDX-License-Identifier: GPL-3.0-or-later
//! Warnings about phishing and forged senders, worked out when a message is read.

use crate::{Result, Service};
use rustlook_core::{FolderRole, PhishingReport};
use rustlook_phishing::{Input, Known};

impl Service {
    /// What makes a stored message suspicious. `None` if nothing does, or if the user wrote it.
    pub fn phishing_report(&self, message_id: i64) -> Result<Option<PhishingReport>> {
        self.phishing_report_with(message_id, None)
    }

    /// The same, looking at `opened` (text and HTML) instead of the stored body: the content of
    /// an encrypted message is only known once it is opened.
    pub fn phishing_report_with(
        &self,
        message_id: i64,
        opened: Option<(Option<&str>, Option<&str>)>,
    ) -> Result<Option<PhishingReport>> {
        // Everything is read first, so as not to hold the database while it is examined.
        let (m, body, raw, own, contacts, imap_host) = {
            let store = self.store();
            let m = store.message(message_id)?;
            let folder = store.folder(m.folder_id)?;
            if matches!(folder.role, Some(FolderRole::Sent | FolderRole::Drafts)) {
                return Ok(None);
            }
            let accounts = store.accounts()?;
            let imap_host = accounts
                .iter()
                .find(|a| a.id == folder.account_id)
                .map(|a| a.imap.host.clone())
                .unwrap_or_default();
            let own: Vec<String> = accounts.into_iter().map(|a| a.email).collect();
            let body = store.message_body(message_id)?;
            (m, body, store.message_raw(message_id)?, own, store.contact_emails()?, imap_host)
        };
        let (text, html) = opened.unwrap_or_else(|| {
            body.as_ref().map(|b| (b.text.as_deref(), b.html.as_deref())).unwrap_or_default()
        });
        let input = Input {
            from_name: m.from.as_ref().and_then(|a| a.name.as_deref()),
            from_email: m.from.as_ref().map(|a| a.email.as_str()),
            raw: raw.as_deref(),
            text,
            html,
        };
        let known = Known { own: &own, contacts: &contacts, imap_host: &imap_host };
        Ok(rustlook_phishing::check(&input, &known))
    }
}

#[cfg(test)]
#[path = "phishing_tests.rs"]
mod tests;
