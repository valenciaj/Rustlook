// SPDX-License-Identifier: GPL-3.0-or-later
//! Queries for automatic archiving.

use crate::{Result, Store};
use chrono::{DateTime, Utc};
use rusqlite::params;
use rustlook_i18n::trf;

/// Message due for archiving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveCandidate {
    pub id: i64,
    pub folder_id: i64,
    pub uid: u32,
    pub date: DateTime<Utc>,
}

impl Store {
    /// Messages in `folder_id` older than `before`, from oldest to newest. Drafts and
    /// snoozed messages are never archived; one that was snoozed counts from when it came back.
    pub fn archive_candidates(
        &self,
        folder_id: i64,
        before: DateTime<Utc>,
        keep_unread: bool,
        keep_flagged: bool,
    ) -> Result<Vec<ArchiveCandidate>> {
        let mut st = self.conn.prepare(
            "SELECT id, folder_id, uid, date FROM messages
             WHERE folder_id = ?1 AND COALESCE(returned_at, date) < ?2 AND draft = 0
               AND snoozed_until IS NULL
               AND (?3 = 0 OR seen = 1) AND (?4 = 0 OR flagged = 0)
             ORDER BY date, id",
        )?;
        let rows = st.query_map(
            params![folder_id, before.to_rfc3339(), keep_unread, keep_flagged],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, u32>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )?;
        let mut out = Vec::new();
        for row in rows {
            let (id, folder_id, uid, date) = row?;
            let date = DateTime::parse_from_rfc3339(&date)
                .map_err(|e| crate::Error::Corrupt(trf!("date {date}: {e}", date = date, e = e)))?
                .with_timezone(&Utc);
            out.push(ArchiveCandidate { id, folder_id, uid, date });
        }
        Ok(out)
    }
}
