// SPDX-License-Identifier: GPL-3.0-or-later
//! Message flags changed here and not yet on the server (`pending_flags`).

use crate::{Error, Result, Store};
use rusqlite::{OptionalExtension, params};
use rustlook_core::Flags;

/// Change to be made on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingFlags {
    pub message_id: i64,
    pub uid: u32,
    /// Flags before the change: only those that differ are touched on the server.
    pub before: Flags,
    pub now: Flags,
}

const SELECT: &str = "SELECT m.id, m.uid, p.seen, p.flagged, p.answered, p.draft,
    m.seen, m.flagged, m.answered, m.draft
    FROM pending_flags p JOIN messages m ON m.id = p.message_id WHERE p.sent = 0";

fn row(r: &rusqlite::Row) -> rusqlite::Result<PendingFlags> {
    let flags = |i: usize| -> rusqlite::Result<Flags> {
        Ok(Flags {
            seen: r.get(i)?,
            flagged: r.get(i + 1)?,
            answered: r.get(i + 2)?,
            draft: r.get(i + 3)?,
        })
    };
    Ok(PendingFlags { message_id: r.get(0)?, uid: r.get(1)?, before: flags(2)?, now: flags(6)? })
}

impl Store {
    /// Changes the flags here and records that the server must be told. `sent`: it already has
    /// been.
    pub fn change_flags(&self, id: i64, flags: Flags, sent: bool) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        // A change still pending keeps its "before".
        tx.execute(
            "INSERT INTO pending_flags (message_id, seen, flagged, answered, draft, sent)
             SELECT id, seen, flagged, answered, draft, ?2 FROM messages WHERE id = ?1
             ON CONFLICT (message_id) DO UPDATE SET seen = excluded.seen,
                 flagged = excluded.flagged, answered = excluded.answered,
                 draft = excluded.draft, sent = excluded.sent
             WHERE pending_flags.sent = 1",
            params![id, sent],
        )?;
        self.set_flags(id, flags)?;
        Ok(tx.commit()?)
    }

    pub fn pending_flags(&self, message_id: i64) -> Result<Option<PendingFlags>> {
        Ok(self.conn.query_row(&format!("{SELECT} AND m.id = ?1"), [message_id], row).optional()?)
    }

    /// Changes of a folder not yet on the server.
    pub fn folder_pending_flags(&self, folder_id: i64) -> Result<Vec<PendingFlags>> {
        let mut st = self.conn.prepare(&format!("{SELECT} AND m.folder_id = ?1 ORDER BY m.uid"))?;
        let rows = st.query_map([folder_id], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The server has `p.now`. If the flags changed again in the meantime, that stays pending.
    pub fn flags_sent(&self, p: &PendingFlags) -> Result<()> {
        let now = match self.message(p.message_id) {
            Err(Error::NotFound) => return Ok(()),
            m => m?.flags,
        };
        let f = p.now;
        self.conn.execute(
            "UPDATE pending_flags SET seen = ?2, flagged = ?3, answered = ?4, draft = ?5, sent = ?6
             WHERE message_id = ?1",
            params![p.message_id, f.seen, f.flagged, f.answered, f.draft, now == f],
        )?;
        Ok(())
    }

    /// Before asking the server for the flags of a folder: from now on, whatever is in
    /// `pending_flags` changed after asking.
    pub fn forget_sent_flags(&self, folder_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM pending_flags WHERE sent = 1
             AND message_id IN (SELECT id FROM messages WHERE folder_id = ?1)",
            [folder_id],
        )?;
        Ok(())
    }

    /// Flags that came from the server. `false`: they changed here in the meantime, and stay.
    pub fn apply_remote_flags(&self, id: i64, flags: Flags) -> Result<bool> {
        let pending: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM pending_flags WHERE message_id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if !pending {
            self.set_flags(id, flags)?;
        }
        Ok(!pending)
    }
}
