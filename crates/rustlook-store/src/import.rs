// SPDX-License-Identifier: GPL-3.0-or-later
//! Queries for importing mail.

use crate::{Result, Store};
use std::collections::HashSet;

impl Store {
    /// Message-ID (without `<>`) of every stored message of an account, so nothing is imported
    /// twice.
    pub fn account_message_ids(&self, account_id: i64) -> Result<HashSet<String>> {
        let mut st = self.conn.prepare(
            "SELECT m.message_id FROM messages m JOIN folders f ON f.id = m.folder_id
             WHERE f.account_id = ?1 AND m.message_id IS NOT NULL",
        )?;
        let ids = st
            .query_map([account_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids.into_iter().map(|i| i.trim().trim_matches(['<', '>']).to_string()).collect())
    }
}
