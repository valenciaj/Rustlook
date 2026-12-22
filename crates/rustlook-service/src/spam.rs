// SPDX-License-Identifier: GPL-3.0-or-later
//! Junk mail: learn from what the user marks and set aside new mail that looks like it.

use crate::{Error, Result, Service};
use rustlook_core::{FolderRole, NewMessage, SpamTotals};
use rustlook_i18n::tr;
use rustlook_mail::imap::ImapClient;
use rustlook_spam::{Count, Input};
use std::collections::{BTreeSet, HashMap};

/// What to do with a newly arrived message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict {
    /// Good or unsure mail: it stays.
    Keep,
    /// The server says so (`X-Spam-Flag: YES`).
    ServerFlag,
    /// The filter says so, with this score (0-1).
    Score(f64),
}

/// Stable key of a message: the Message-ID, or a fingerprint of the sender, subject and date
/// if it has none. The `sin-id:` prefix is stored in existing databases: do not change it.
fn key(message_id: Option<&str>, from: Option<&str>, subject: &str, date: i64) -> String {
    match message_id {
        Some(id) if !id.trim().is_empty() => id.trim().to_string(),
        _ => format!("sin-id:{}|{}|{}", from.unwrap_or_default(), subject, date),
    }
}

fn server_says_spam(raw: Option<&[u8]>) -> bool {
    let Some(raw) = raw else { return false };
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(raw.len().min(64 * 1024));
    let headers = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
    headers.lines().any(|l| {
        let l = l.trim();
        l.strip_prefix("x-spam-flag:").is_some_and(|v| v.trim().starts_with("yes"))
            || l.strip_prefix("x-spam-status:").is_some_and(|v| v.trim().starts_with("yes"))
    })
}

impl Service {
    pub fn spam_stats(&self) -> Result<SpamTotals> {
        Ok(self.store().spam_totals()?)
    }

    /// Forgets everything learned.
    pub fn spam_reset(&self) -> Result<()> {
        Ok(self.store().spam_reset()?)
    }

    /// Has it learned enough to decide?
    pub fn spam_ready(&self) -> Result<bool> {
        let t = self.store().spam_totals()?;
        let min = self.settings().spam.min_trained;
        Ok(t.spam >= min && t.ham >= min)
    }

    fn spam_score(&self, tokens: &BTreeSet<String>) -> Result<f64> {
        let store = self.store();
        let t = store.spam_totals()?;
        let counts: HashMap<String, Count> = store
            .spam_counts(tokens.iter().map(String::as_str))?
            .into_iter()
            .map(|(k, (spam, ham))| (k, Count { spam, ham }))
            .collect();
        Ok(rustlook_spam::score(tokens, Count { spam: t.spam, ham: t.ham }, &counts))
    }

    /// Score (0-1) of a stored message.
    pub fn spam_score_of(&self, message_id: i64) -> Result<f64> {
        let (tokens, _) = self.stored_tokens(message_id)?;
        self.spam_score(&tokens)
    }

    fn stored_tokens(&self, message_id: i64) -> Result<(BTreeSet<String>, String)> {
        let store = self.store();
        let m = store.message(message_id)?;
        let body = store.message_body(message_id)?;
        let from = m.from.as_ref().map(|a| a.email.as_str());
        let input = Input {
            subject: &m.subject,
            from,
            text: body.as_ref().and_then(|b| b.text.as_deref()),
            html: body.as_ref().and_then(|b| b.html.as_deref()),
        };
        let k = key(m.message_id.as_deref(), from, &m.subject, m.date.timestamp());
        Ok((rustlook_spam::tokens(&input), k))
    }

    /// Learns a stored message as spam or as good (without moving it). `false` if it was already
    /// learned that way.
    pub fn train_spam(&self, message_id: i64, is_spam: bool) -> Result<bool> {
        let (tokens, k) = self.stored_tokens(message_id)?;
        let tokens: Vec<String> = tokens.into_iter().collect();
        Ok(self.store().spam_train(&k, &tokens, is_spam)?)
    }

    /// "Spam" / "Not spam": learns and moves it to Junk or, if it was there, to the inbox.
    pub async fn mark_spam(&self, message_id: i64, is_spam: bool) -> Result<()> {
        self.train_spam(message_id, is_spam)?;
        let (src_role, junk, inbox) = {
            let store = self.store();
            let m = store.message(message_id)?;
            let src = store.folder(m.folder_id)?;
            let folders = store.folders(src.account_id)?;
            let find = |r| folders.iter().find(|f| f.role == Some(r)).map(|f| f.id);
            (src.role, find(FolderRole::Junk), find(FolderRole::Inbox))
        };
        let target = match (is_spam, src_role) {
            (true, Some(FolderRole::Junk)) => None,
            (true, _) => Some(
                junk.ok_or_else(|| Error::Action(tr("the account has no junk folder").into()))?,
            ),
            (false, Some(FolderRole::Junk)) => inbox,
            (false, _) => None,
        };
        if let Some(t) = target {
            self.move_message_untrained(message_id, t).await?;
        }
        Ok(())
    }

    /// What to do with a new message according to the filter.
    pub fn spam_verdict(&self, m: &NewMessage) -> Result<Verdict> {
        let cfg = self.settings().spam;
        if !cfg.enabled {
            return Ok(Verdict::Keep);
        }
        let from = m.from.as_ref().map(|a| a.email.as_str());
        // If the user already said what this message is (e.g. took it out of Junk and it reaches
        // the inbox again), their opinion prevails.
        let k = key(m.message_id.as_deref(), from, &m.subject, m.date.timestamp());
        match self.store().spam_trained(&k)? {
            Some(false) => return Ok(Verdict::Keep),
            Some(true) => return Ok(Verdict::Score(1.0)),
            None => {}
        }
        if cfg.trust_server && server_says_spam(m.raw.as_deref()) {
            return Ok(Verdict::ServerFlag);
        }
        if !self.spam_ready()? {
            return Ok(Verdict::Keep);
        }
        // Anything from someone in the address book is never spam.
        if let Some(f) = from
            && self.store().contact_exists(f)?
        {
            return Ok(Verdict::Keep);
        }
        let tokens = rustlook_spam::tokens(&Input {
            subject: &m.subject,
            from,
            text: m.body_text.as_deref(),
            html: m.body_html.as_deref(),
        });
        let score = self.spam_score(&tokens)?;
        if score * 100.0 >= cfg.threshold as f64 {
            Ok(Verdict::Score(score))
        } else {
            Ok(Verdict::Keep)
        }
    }

    /// Moves new mail that looks like spam to Junk (inbox already selected in `client`). Returns
    /// the messages moved.
    pub(crate) async fn filter_spam(
        &self,
        account_id: i64,
        client: &mut ImapClient,
        arrived: &[(i64, NewMessage)],
    ) -> Result<Vec<i64>> {
        let junk = self
            .store()
            .folders(account_id)?
            .into_iter()
            .find(|f| f.role == Some(FolderRole::Junk))
            .map(|f| f.path);
        let Some(junk) = junk else { return Ok(Vec::new()) };
        let mark_read = self.settings().spam.mark_read;
        let mut removed = Vec::new();
        for (id, m) in arrived {
            let verdict = self.spam_verdict(m)?;
            if verdict == Verdict::Keep {
                continue;
            }
            if mark_read && !m.flags.seen {
                client.store_flags(m.uid, rustlook_core::Flags { seen: true, ..m.flags }).await?;
            }
            client.move_messages(&[m.uid], &junk).await?;
            self.store().delete_message(*id)?;
            removed.push(*id);
            tracing::info!(uid = m.uid, ?verdict, "set aside as junk");
        }
        Ok(removed)
    }
}

#[cfg(test)]
#[path = "spam_tests.rs"]
mod tests;
