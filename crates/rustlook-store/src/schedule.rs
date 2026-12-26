// SPDX-License-Identifier: GPL-3.0-or-later
//! Scheduled messages and follow-ups.

use crate::{Error, Result, Store};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Row, params};
use rustlook_core::{
    Address, FollowUp, FollowUpStatus, NewScheduled, OutgoingMessage, ScheduleStatus,
    ScheduledMessage,
};
use rustlook_i18n::{tr, trf};

fn ts(d: DateTime<Utc>) -> String {
    d.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn parse_ts(s: String) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&s).map(|d| d.to_utc()).map_err(|_| Error::Corrupt(s))
}

const SCHEDULED_COLS: &str = "id, account_id, send_at, message, follow_up_days, status, \
                              attempts, last_error, created_at";

fn scheduled_row(r: &Row) -> rusqlite::Result<Result<ScheduledMessage>> {
    let (send_at, json, status, created): (String, String, String, String) =
        (r.get(2)?, r.get(3)?, r.get(5)?, r.get(8)?);
    let (id, account_id, days, attempts, last_error) =
        (r.get(0)?, r.get(1)?, r.get(4)?, r.get(6)?, r.get(7)?);
    Ok((|| {
        Ok(ScheduledMessage {
            id,
            account_id,
            send_at: parse_ts(send_at)?,
            message: serde_json::from_str::<OutgoingMessage>(&json)
                .map_err(|e| Error::Corrupt(e.to_string()))?,
            follow_up_days: days,
            status: ScheduleStatus::parse(&status).ok_or(Error::Corrupt(status))?,
            attempts,
            last_error,
            created_at: parse_ts(created)?,
        })
    })())
}

const FOLLOW_COLS: &str =
    "id, account_id, message_id, subject, recipients, sent_at, due_at, replied_at, dismissed";

fn follow_row(now: DateTime<Utc>) -> impl Fn(&Row) -> rusqlite::Result<Result<FollowUp>> {
    move |r| {
        let (recipients, sent, due, replied): (String, String, String, Option<String>) =
            (r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?);
        let (id, account_id, message_id, subject, dismissed): (i64, i64, String, String, bool) =
            (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(8)?);
        Ok((|| {
            let due_at = parse_ts(due)?;
            let replied_at = replied.map(parse_ts).transpose()?;
            let status = if dismissed {
                FollowUpStatus::Dismissed
            } else if replied_at.is_some() {
                FollowUpStatus::Replied
            } else if due_at <= now {
                FollowUpStatus::Due
            } else {
                FollowUpStatus::Waiting
            };
            Ok(FollowUp {
                id,
                account_id,
                message_id,
                subject,
                recipients: serde_json::from_str::<Vec<Address>>(&recipients)
                    .map_err(|e| Error::Corrupt(e.to_string()))?,
                sent_at: parse_ts(sent)?,
                due_at,
                status,
                replied_at,
            })
        })())
    }
}

fn collect<T>(rows: impl Iterator<Item = rusqlite::Result<Result<T>>>) -> Result<Vec<T>> {
    rows.map(|r| r?).collect()
}

impl Store {
    // ---- Scheduled messages ----

    pub fn add_scheduled(&self, account_id: i64, new: &NewScheduled) -> Result<ScheduledMessage> {
        let json =
            serde_json::to_string(&new.message).map_err(|e| Error::Invalid(e.to_string()))?;
        self.conn.execute(
            "INSERT INTO scheduled_messages (account_id, send_at, message, follow_up_days)
             VALUES (?1, ?2, ?3, ?4)",
            params![account_id, ts(new.send_at), json, new.follow_up_days],
        )?;
        self.scheduled(self.conn.last_insert_rowid())
    }

    pub fn scheduled(&self, id: i64) -> Result<ScheduledMessage> {
        self.conn
            .query_row(
                &format!("SELECT {SCHEDULED_COLS} FROM scheduled_messages WHERE id = ?1"),
                [id],
                scheduled_row,
            )
            .optional()?
            .ok_or(Error::NotFound)?
    }

    /// All scheduled messages, the next one first.
    pub fn scheduled_messages(&self) -> Result<Vec<ScheduledMessage>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {SCHEDULED_COLS} FROM scheduled_messages ORDER BY send_at, id"
        ))?;
        collect(st.query_map([], scheduled_row)?)
    }

    /// Ids of the pending ones whose time has come.
    pub fn due_scheduled(&self, now: DateTime<Utc>) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT id FROM scheduled_messages WHERE status = 'pending' AND send_at <= ?1
             ORDER BY send_at, id",
        )?;
        Ok(st.query_map([ts(now)], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Moves to "sending" if it was still pending. `false` if someone else took it already or it
    /// was cancelled.
    pub fn claim_scheduled(&self, id: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE scheduled_messages SET status = 'sending' WHERE id = ?1 AND status = 'pending'",
            [id],
        )? == 1)
    }

    /// Send failure: retried at `retry_at`, or left as failed if it is `None`.
    pub fn scheduled_failed(
        &self,
        id: i64,
        error: &str,
        retry_at: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let n = match retry_at {
            Some(at) => self.conn.execute(
                "UPDATE scheduled_messages SET status = 'pending', attempts = attempts + 1,
                 last_error = ?2, send_at = ?3 WHERE id = ?1",
                params![id, error, ts(at)],
            )?,
            None => self.conn.execute(
                "UPDATE scheduled_messages SET status = 'failed', attempts = attempts + 1,
                 last_error = ?2 WHERE id = ?1",
                params![id, error],
            )?,
        };
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    /// Changes the time (and goes back to pending, e.g. after a failure). Not valid while it is
    /// being sent.
    pub fn reschedule(&self, id: i64, send_at: DateTime<Utc>) -> Result<ScheduledMessage> {
        let n = self.conn.execute(
            "UPDATE scheduled_messages SET send_at = ?2, status = 'pending', attempts = 0,
             last_error = NULL WHERE id = ?1 AND status != 'sending'",
            params![id, ts(send_at)],
        )?;
        if n == 0 {
            let s = self.scheduled(id)?;
            return Err(Error::Conflict(trf!("the message “{}” is being sent", s.message.subject)));
        }
        self.scheduled(id)
    }

    /// Cancels a scheduled message (or records it as sent). Not valid while it is being sent.
    pub fn delete_scheduled(&self, id: i64) -> Result<OutgoingMessage> {
        let s = self.scheduled(id)?;
        let n = self.conn.execute(
            "DELETE FROM scheduled_messages WHERE id = ?1 AND status != 'sending'",
            [id],
        )?;
        if n == 0 {
            return Err(Error::Conflict(trf!("the message “{}” is being sent", s.message.subject)));
        }
        Ok(s.message)
    }

    /// Removes a scheduled message after sending it.
    pub fn finish_scheduled(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM scheduled_messages WHERE id = ?1", [id])?;
        Ok(())
    }

    /// At startup: whatever was left "sending" (closed halfway) becomes failed, so the user
    /// checks Sent before resending and it does not go out twice.
    pub fn recover_interrupted_scheduled(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE scheduled_messages SET status = 'failed',
             last_error = ?1
             WHERE status = 'sending'",
            [tr("Rustlook was closed while sending; check Sent before retrying")],
        )?)
    }

    // ---- Follow-ups ----

    pub fn add_follow_up(
        &self,
        account_id: i64,
        message_id: &str,
        subject: &str,
        recipients: &[Address],
        sent_at: DateTime<Utc>,
        due_at: DateTime<Utc>,
    ) -> Result<FollowUp> {
        let rec = serde_json::to_string(recipients).map_err(|e| Error::Invalid(e.to_string()))?;
        self.conn.execute(
            "INSERT INTO follow_ups (account_id, message_id, subject, recipients, sent_at, due_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (account_id, message_id) DO UPDATE SET due_at = excluded.due_at,
               notified = 0, dismissed = 0",
            params![account_id, message_id, subject, rec, ts(sent_at), ts(due_at)],
        )?;
        let id = self.conn.query_row(
            "SELECT id FROM follow_ups WHERE account_id = ?1 AND message_id = ?2",
            params![account_id, message_id],
            |r| r.get(0),
        )?;
        self.follow_up(id, sent_at)
    }

    pub fn follow_up(&self, id: i64, now: DateTime<Utc>) -> Result<FollowUp> {
        self.conn
            .query_row(
                &format!("SELECT {FOLLOW_COLS} FROM follow_ups WHERE id = ?1"),
                [id],
                follow_row(now),
            )
            .optional()?
            .ok_or(Error::NotFound)?
    }

    /// Follow-ups, the earliest due first. With `open_only`, only those waiting or overdue.
    pub fn follow_ups(&self, now: DateTime<Utc>, open_only: bool) -> Result<Vec<FollowUp>> {
        let filter = if open_only { "WHERE replied_at IS NULL AND dismissed = 0" } else { "" };
        let mut st = self.conn.prepare(&format!(
            "SELECT {FOLLOW_COLS} FROM follow_ups {filter} ORDER BY due_at, id"
        ))?;
        collect(st.query_map([], follow_row(now))?)
    }

    /// Marks as answered the follow-ups whose reply has been downloaded (a message in the same
    /// account whose In-Reply-To is the sent one). A read receipt is not a reply. Returns how many.
    pub fn resolve_replied_follow_ups(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE follow_ups SET replied_at = (
                SELECT MIN(m.date) FROM messages m JOIN folders f ON f.id = m.folder_id
                WHERE f.account_id = follow_ups.account_id AND m.in_reply_to = follow_ups.message_id
                  AND m.is_receipt = 0
                  AND (f.role IS NULL OR f.role NOT IN ('sent','drafts','trash','junk')))
             WHERE replied_at IS NULL AND dismissed = 0 AND EXISTS (
                SELECT 1 FROM messages m JOIN folders f ON f.id = m.folder_id
                WHERE f.account_id = follow_ups.account_id AND m.in_reply_to = follow_ups.message_id
                  AND m.is_receipt = 0
                  AND (f.role IS NULL OR f.role NOT IN ('sent','drafts','trash','junk')))",
            [],
        )?)
    }

    /// Due without a reply and not yet notified; they get marked as notified.
    pub fn take_due_follow_ups(&self, now: DateTime<Utc>) -> Result<Vec<FollowUp>> {
        let tx = self.conn.unchecked_transaction()?;
        let list = {
            let mut st = tx.prepare(&format!(
                "SELECT {FOLLOW_COLS} FROM follow_ups WHERE notified = 0 AND replied_at IS NULL
                 AND dismissed = 0 AND due_at <= ?1 ORDER BY due_at, id"
            ))?;
            collect(st.query_map([ts(now)], follow_row(now))?)?
        };
        for f in &list {
            tx.execute("UPDATE follow_ups SET notified = 1 WHERE id = ?1", [f.id])?;
        }
        tx.commit()?;
        Ok(list)
    }

    /// Dismiss the reminder (no need to keep waiting).
    pub fn dismiss_follow_up(&self, id: i64) -> Result<()> {
        let n = self.conn.execute("UPDATE follow_ups SET dismissed = 1 WHERE id = ?1", [id])?;
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    /// Snooze: new date, and it will notify again.
    pub fn snooze_follow_up(&self, id: i64, due_at: DateTime<Utc>) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE follow_ups SET due_at = ?2, notified = 0, dismissed = 0 WHERE id = ?1",
            params![id, ts(due_at)],
        )?;
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    /// Deletes those answered or dismissed before `before`.
    pub fn purge_follow_ups(&self, before: DateTime<Utc>) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM follow_ups WHERE (dismissed = 1 AND due_at < ?1)
             OR (replied_at IS NOT NULL AND replied_at < ?1)",
            [ts(before)],
        )?)
    }
}
