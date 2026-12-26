// SPDX-License-Identifier: GPL-3.0-or-later
//! Read receipts received, and what was decided about the ones asked for.

use crate::pim::{parse_ts, ts};
use crate::{Error, Result, Store};
use rusqlite::{OptionalExtension, params};
use rustlook_core::{Address, Receipt, ReceiptAnswer, ReceiptKind};

impl Store {
    /// The message is a receipt: it does not count as a reply.
    pub fn mark_as_receipt(&self, id: i64) -> Result<()> {
        match self.conn.execute("UPDATE messages SET is_receipt = 1 WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Notes a receipt for the message `original_id`. Of each person the first one is kept, but
    /// "displayed" replaces "deleted".
    pub fn add_receipt(&self, account_id: i64, original_id: &str, r: &Receipt) -> Result<()> {
        self.conn.execute(
            "INSERT INTO receipts (account_id, original_id, email, name, kind, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (account_id, original_id, email) DO UPDATE
             SET name = excluded.name, kind = excluded.kind, at = excluded.at
             WHERE (excluded.kind = kind AND excluded.at < at)
                OR (excluded.kind = 'displayed' AND kind <> 'displayed')",
            params![account_id, original_id, r.from.email, r.from.name, r.kind.as_str(), ts(r.at)],
        )?;
        Ok(())
    }

    pub fn receipts(&self, account_id: i64, original_id: &str) -> Result<Vec<Receipt>> {
        let mut st = self.conn.prepare(
            "SELECT name, email, kind, at FROM receipts
             WHERE account_id = ?1 AND original_id = ?2 ORDER BY at, email",
        )?;
        let rows = st.query_map(params![account_id, original_id], |r| {
            let from = Address { name: r.get(0)?, email: r.get(1)? };
            Ok((from, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })?;
        rows.map(|row| {
            let (from, kind, at) = row?;
            let kind = ReceiptKind::parse(&kind).ok_or_else(|| Error::Corrupt(kind.clone()))?;
            Ok(Receipt { from, kind, at: parse_ts(at)? })
        })
        .collect()
    }

    pub fn receipt_answer(
        &self,
        account_id: i64,
        message_id: &str,
    ) -> Result<Option<ReceiptAnswer>> {
        let found: Option<String> = self
            .conn
            .query_row(
                "SELECT answer FROM receipt_answers WHERE account_id = ?1 AND message_id = ?2",
                params![account_id, message_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.as_deref().and_then(ReceiptAnswer::parse))
    }

    /// Notes the decision. `false` if there already was one, which stays.
    pub fn add_receipt_answer(
        &self,
        account_id: i64,
        message_id: &str,
        answer: ReceiptAnswer,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO receipt_answers (account_id, message_id, answer)
             VALUES (?1, ?2, ?3)",
            params![account_id, message_id, answer.as_str()],
        )?;
        Ok(n > 0)
    }

    /// Forgets the decision: the receipt could not be sent.
    pub fn delete_receipt_answer(&self, account_id: i64, message_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM receipt_answers WHERE account_id = ?1 AND message_id = ?2",
            params![account_id, message_id],
        )?;
        Ok(())
    }
}
