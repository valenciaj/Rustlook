// SPDX-License-Identifier: GPL-3.0-or-later
//! What the junk mail filter has learned.

use crate::{Result, Store};
use rusqlite::{Connection, OptionalExtension, params};
use rustlook_core::SpamTotals;
use std::collections::HashMap;

impl Store {
    pub fn spam_totals(&self) -> Result<SpamTotals> {
        Ok(self.conn.query_row("SELECT spam, ham FROM spam_totals WHERE id = 1", [], |r| {
            Ok(SpamTotals { spam: r.get(0)?, ham: r.get(1)? })
        })?)
    }

    /// Times each known word was seen in spam and in good mail.
    pub fn spam_counts<'a>(
        &self,
        tokens: impl IntoIterator<Item = &'a str>,
    ) -> Result<HashMap<String, (u32, u32)>> {
        let mut st =
            self.conn.prepare_cached("SELECT spam, ham FROM spam_tokens WHERE token = ?1")?;
        let mut out = HashMap::new();
        for t in tokens {
            if let Some(c) =
                st.query_row([t], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?))).optional()?
            {
                out.insert(t.to_string(), c);
            }
        }
        Ok(out)
    }

    /// How a message was learned, if it was.
    pub fn spam_trained(&self, key: &str) -> Result<Option<bool>> {
        Ok(self
            .conn
            .query_row("SELECT is_spam FROM spam_trained WHERE message_key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Learns a message as spam or as good. If it had been learned the other way round, undoes
    /// that first; if it was already the same, does nothing (`false`).
    pub fn spam_train(&self, key: &str, tokens: &[String], is_spam: bool) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let new = train(&tx, key, tokens, is_spam)?;
        tx.commit()?;
        Ok(new)
    }

    /// Forgets a learned message.
    pub fn spam_forget(&self, key: &str) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let known = forget(&tx, key)?;
        tx.commit()?;
        Ok(known)
    }

    /// Deletes everything learned.
    pub fn spam_reset(&self) -> Result<()> {
        self.conn.execute_batch(
            "DELETE FROM spam_tokens; DELETE FROM spam_trained;
             UPDATE spam_totals SET spam = 0, ham = 0 WHERE id = 1;",
        )?;
        Ok(())
    }
}

pub(crate) fn train(tx: &Connection, key: &str, tokens: &[String], is_spam: bool) -> Result<bool> {
    let before: Option<(bool, String)> = tx
        .query_row("SELECT is_spam, tokens FROM spam_trained WHERE message_key = ?1", [key], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    if let Some((was, old)) = &before {
        if *was == is_spam {
            return Ok(false);
        }
        adjust(tx, old.lines(), *was, -1)?;
    }
    adjust(tx, tokens.iter().map(String::as_str), is_spam, 1)?;
    tx.execute(
        "INSERT INTO spam_trained (message_key, is_spam, tokens) VALUES (?1, ?2, ?3)
         ON CONFLICT (message_key) DO UPDATE SET is_spam = excluded.is_spam, tokens = excluded.tokens",
        params![key, is_spam, tokens.join("\n")],
    )?;
    Ok(true)
}

pub(crate) fn forget(tx: &Connection, key: &str) -> Result<bool> {
    let before: Option<(bool, String)> = tx
        .query_row("SELECT is_spam, tokens FROM spam_trained WHERE message_key = ?1", [key], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let Some((was, old)) = before else { return Ok(false) };
    adjust(tx, old.lines(), was, -1)?;
    tx.execute("DELETE FROM spam_trained WHERE message_key = ?1", [key])?;
    Ok(true)
}

fn adjust<'a>(
    tx: &Connection,
    tokens: impl Iterator<Item = &'a str>,
    is_spam: bool,
    delta: i64,
) -> Result<()> {
    let col = if is_spam { "spam" } else { "ham" };
    {
        let mut up = tx.prepare_cached(&format!(
            "INSERT INTO spam_tokens (token, {col}) VALUES (?1, MAX(?2, 0))
             ON CONFLICT (token) DO UPDATE SET {col} = MAX({col} + ?2, 0)"
        ))?;
        for t in tokens.filter(|t| !t.is_empty()) {
            up.execute(params![t, delta])?;
        }
    }
    tx.execute(
        &format!("UPDATE spam_totals SET {col} = MAX({col} + ?1, 0) WHERE id = 1"),
        [delta],
    )?;
    tx.execute("DELETE FROM spam_tokens WHERE spam = 0 AND ham = 0", [])?;
    Ok(())
}
