// SPDX-License-Identifier: GPL-3.0-or-later
//! Meetings organized from here, with their guests, and invitations received.

use crate::pim::{parse_ts, ts};
use crate::{Error, Result, Store};
use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use rustlook_core::{Address, Attendance, Guest, Meeting};

/// What is kept of a received invitation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InvitationRecord {
    /// Email of the organizer.
    pub organizer: String,
    pub sequence: i64,
    /// When the organizer wrote that version.
    pub stamp: DateTime<Utc>,
    pub response: Option<Attendance>,
    pub cancelled: bool,
    pub event_id: Option<i64>,
}

fn occurrence(at: Option<DateTime<Utc>>) -> String {
    at.map(ts).unwrap_or_default()
}

impl Store {
    // ---------- Meetings organized from here ----------

    pub fn meeting(&self, event_id: i64) -> Result<Option<Meeting>> {
        let found = self
            .conn
            .query_row(
                "SELECT account_id, uid, sequence FROM meetings WHERE event_id = ?1",
                [event_id],
                |r| {
                    Ok(Meeting {
                        event_id,
                        account_id: r.get(0)?,
                        uid: r.get(1)?,
                        sequence: r.get(2)?,
                        guests: Vec::new(),
                    })
                },
            )
            .optional()?;
        let Some(mut meeting) = found else { return Ok(None) };
        let mut st = self.conn.prepare(
            "SELECT name, email, status FROM meeting_guests WHERE event_id = ?1 ORDER BY position",
        )?;
        let rows = st.query_map([event_id], |r| {
            Ok(Guest {
                address: Address { name: r.get(0)?, email: r.get(1)? },
                status: Attendance::from_ical(&r.get::<_, String>(2)?),
            })
        })?;
        meeting.guests = rows.collect::<rusqlite::Result<_>>()?;
        Ok(Some(meeting))
    }

    /// The meeting of this account that its guests know as `uid`.
    pub fn meeting_by_uid(&self, account_id: i64, uid: &str) -> Result<Option<Meeting>> {
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT event_id FROM meetings WHERE account_id = ?1 AND uid = ?2",
                params![account_id, uid],
                |r| r.get(0),
            )
            .optional()?;
        id.map_or(Ok(None), |id| self.meeting(id))
    }

    /// What the guests were last told: `(when, details)`.
    pub fn meeting_sent(&self, event_id: i64) -> Result<Option<(String, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT sent_when, sent_details FROM meetings WHERE event_id = ?1",
                [event_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Stores the meeting and its guests. Whoever stays with an answer keeps its date.
    pub fn save_meeting(&self, m: &Meeting, sent: (&str, &str)) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO meetings (event_id, account_id, uid, sequence, sent_when, sent_details)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (event_id) DO UPDATE SET account_id = ?2, uid = ?3, sequence = ?4,
             sent_when = ?5, sent_details = ?6",
            params![m.event_id, m.account_id, m.uid, m.sequence, sent.0, sent.1],
        )?;
        tx.execute("UPDATE meeting_guests SET position = -1 WHERE event_id = ?1", [m.event_id])?;
        for (i, g) in m.guests.iter().enumerate() {
            tx.execute(
                "INSERT INTO meeting_guests (event_id, position, email, name, status)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (event_id, email) DO UPDATE SET position = ?2, name = ?4, status = ?5",
                params![m.event_id, i as i64, g.address.email, g.address.name, g.status.as_ical()],
            )?;
        }
        tx.execute(
            "DELETE FROM meeting_guests WHERE event_id = ?1 AND position < 0",
            [m.event_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The event stays, but it is no longer a meeting.
    pub fn delete_meeting(&self, event_id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM meetings WHERE event_id = ?1", [event_id])?;
        Ok(())
    }

    /// Notes a guest's answer, unless there is a later one. `false` if nothing was changed.
    pub fn set_guest_status(
        &self,
        event_id: i64,
        email: &str,
        status: Attendance,
        at: DateTime<Utc>,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE meeting_guests SET status = ?3, replied_at = ?4
             WHERE event_id = ?1 AND email = ?2 AND (replied_at IS NULL OR replied_at < ?4)",
            params![event_id, email, status.as_ical(), ts(at)],
        )?;
        Ok(n > 0)
    }

    // ---------- Invitations received ----------

    pub fn invitation_record(
        &self,
        account_id: i64,
        uid: &str,
        day: Option<DateTime<Utc>>,
    ) -> Result<Option<InvitationRecord>> {
        let found = self
            .conn
            .query_row(
                "SELECT organizer, sequence, response, cancelled, event_id, stamp FROM invitations
                 WHERE account_id = ?1 AND uid = ?2 AND occurrence = ?3",
                params![account_id, uid, occurrence(day)],
                |r| {
                    let record = InvitationRecord {
                        organizer: r.get(0)?,
                        sequence: r.get(1)?,
                        stamp: DateTime::UNIX_EPOCH,
                        response: r.get::<_, Option<String>>(2)?.map(|s| Attendance::from_ical(&s)),
                        cancelled: r.get(3)?,
                        event_id: r.get(4)?,
                    };
                    Ok((record, r.get::<_, String>(5)?))
                },
            )
            .optional()?;
        found.map(|(r, at)| Ok(InvitationRecord { stamp: parse_ts(at)?, ..r })).transpose()
    }

    pub fn save_invitation(
        &self,
        account_id: i64,
        uid: &str,
        day: Option<DateTime<Utc>>,
        i: &InvitationRecord,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO invitations
             (account_id, uid, occurrence, organizer, sequence, response, cancelled, event_id,
              stamp)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                account_id,
                uid,
                occurrence(day),
                i.organizer,
                i.sequence,
                i.response.map(Attendance::as_ical),
                i.cancelled,
                i.event_id,
                ts(i.stamp)
            ],
        )?;
        Ok(())
    }

    /// Who organizes this event, if it came from an invitation.
    pub fn event_organizer(&self, event_id: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT i.organizer FROM invitations i JOIN events e ON e.id = ?1
                 WHERE i.occurrence = '' AND (i.event_id = e.id OR i.uid = e.uid) LIMIT 1",
                [event_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Event with that UID in any calendar.
    pub fn event_by_uid(&self, uid: &str) -> Result<Option<rustlook_core::Event>> {
        let id: Option<i64> = self
            .conn
            .query_row("SELECT id FROM events WHERE uid = ?1 ORDER BY id LIMIT 1", [uid], |r| {
                r.get(0)
            })
            .optional()?;
        match id.map(|id| self.event(id)) {
            None | Some(Err(Error::NotFound)) => Ok(None),
            Some(e) => e.map(Some),
        }
    }
}
