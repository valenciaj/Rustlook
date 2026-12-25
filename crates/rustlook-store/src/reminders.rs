// SPDX-License-Identifier: GPL-3.0-or-later
//! Event notices: how they are stored and which ones were already shown.

use crate::pim::ts;
use crate::{Result, Store};
use chrono::{DateTime, Utc};
use rusqlite::params;
use rustlook_core::Reminder;

/// Value of the `reminder` column.
pub(crate) fn to_db(r: Reminder) -> Option<String> {
    match r {
        Reminder::Default => None,
        Reminder::None => Some("none".into()),
        Reminder::Minutes(m) => Some(m.to_string()),
    }
}

pub(crate) fn from_db(s: Option<String>) -> Reminder {
    match s.as_deref() {
        None => Reminder::Default,
        Some(s) => s.parse().map(Reminder::Minutes).unwrap_or(Reminder::None),
    }
}

impl Store {
    /// Furthest notice set on an event itself, in minutes before its start (0 if there is none).
    pub fn longest_reminder(&self) -> Result<i32> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(CAST(reminder AS INTEGER)), 0) FROM events
             WHERE reminder IS NOT NULL",
            [],
            |r| r.get::<_, i32>(0),
        )?)
    }

    /// Have the notices of this calendar's events been read from the server?
    pub fn calendar_reminders_read(&self, calendar_id: i64) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT reminders_read FROM calendars WHERE id = ?1",
            [calendar_id],
            |r| r.get(0),
        )?)
    }

    pub fn set_calendar_reminders_read(&self, calendar_id: i64) -> Result<()> {
        self.conn
            .execute("UPDATE calendars SET reminders_read = 1 WHERE id = ?1", [calendar_id])?;
        Ok(())
    }

    /// Records a notice as shown. `false` if it already was.
    pub fn mark_reminder_shown(
        &self,
        event_id: i64,
        start: DateTime<Utc>,
        remind_at: DateTime<Utc>,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO event_reminders_shown (event_id, start_at, remind_at)
             VALUES (?1, ?2, ?3)",
            params![event_id, ts(start), ts(remind_at)],
        )?;
        Ok(n > 0)
    }

    /// Forgets the shown notices of occurrences that started before `before`.
    pub fn purge_shown_reminders(&self, before: DateTime<Utc>) -> Result<usize> {
        Ok(self
            .conn
            .execute("DELETE FROM event_reminders_shown WHERE start_at < ?1", [ts(before)])?)
    }
}
