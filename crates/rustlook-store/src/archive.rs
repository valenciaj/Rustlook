// SPDX-License-Identifier: GPL-3.0-or-later
//! Consultas del archivado automático.

use crate::{Result, Store};
use chrono::{DateTime, Utc};
use rusqlite::params;

/// Mensaje que toca archivar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveCandidate {
    pub id: i64,
    pub folder_id: i64,
    pub uid: u32,
    pub date: DateTime<Utc>,
}

impl Store {
    /// Mensajes de `folder_id` anteriores a `before`, del más antiguo al más reciente.
    /// Los borradores nunca se archivan.
    pub fn archive_candidates(
        &self,
        folder_id: i64,
        before: DateTime<Utc>,
        keep_unread: bool,
        keep_flagged: bool,
    ) -> Result<Vec<ArchiveCandidate>> {
        let mut st = self.conn.prepare(
            "SELECT id, folder_id, uid, date FROM messages
             WHERE folder_id = ?1 AND date < ?2 AND draft = 0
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
                .map_err(|e| crate::Error::Corrupt(format!("fecha {date}: {e}")))?
                .with_timezone(&Utc);
            out.push(ArchiveCandidate { id, folder_id, uid, date });
        }
        Ok(out)
    }
}
