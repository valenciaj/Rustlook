// SPDX-License-Identifier: GPL-3.0-or-later
//! Snoozed messages. They stay in their folder, on the server too, but the folder lists and the
//! unread counts leave them out until their time comes.

use crate::{Error, MESSAGE_SELECT, Result, Store, row_to_summary};
use chrono::{DateTime, Utc};
use rusqlite::params;
use rustlook_core::MessageSummary;

impl Store {
    /// Hides a message until `until`, or shows it again in its place (`None`).
    pub fn set_snoozed(&self, id: i64, until: Option<DateTime<Utc>>) -> Result<()> {
        match self.conn.execute(
            "UPDATE messages SET snoozed_until = ?2 WHERE id = ?1",
            params![id, until.map(|d| d.to_rfc3339())],
        )? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Snoozed messages of every account, the first to come back on top.
    pub fn snoozed_messages(&self) -> Result<Vec<MessageSummary>> {
        let mut st = self.conn.prepare(&format!(
            "{MESSAGE_SELECT} WHERE m.snoozed_until IS NOT NULL ORDER BY m.snoozed_until, m.id"
        ))?;
        let rows: Vec<_> = st.query_map([], row_to_summary)?.collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|s| self.with_addresses(s?)).collect()
    }

    pub fn snoozed_count(&self) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE snoozed_until IS NOT NULL",
            [],
            |r| r.get(0),
        )?)
    }

    /// Brings back the messages whose time has come and returns them.
    pub fn wake_snoozed(&self, now: DateTime<Utc>) -> Result<Vec<MessageSummary>> {
        let mut st = self.conn.prepare(
            "UPDATE messages SET returned_at = snoozed_until, snoozed_until = NULL
             WHERE snoozed_until <= ?1 RETURNING id",
        )?;
        let ids: Vec<i64> =
            st.query_map([now.to_rfc3339()], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        ids.into_iter().map(|id| self.message(id)).collect()
    }
}
