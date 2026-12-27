// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendars, events, address books and contacts.

use crate::{DavCollection, Error, Result, Store, reminders};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Row, params};
use rustlook_core::{
    AddressBook, Calendar, Contact, CustomField, Event, NewCalendar, NewContact, NewEvent,
};
use rustlook_i18n::{tr, trf};

pub(crate) fn ts(d: DateTime<Utc>) -> String {
    d.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub(crate) fn parse_ts(s: String) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&s).map(|d| d.to_utc()).map_err(|_| Error::Corrupt(s))
}

pub(crate) fn invalid(e: rustlook_core::Error) -> Error {
    match e {
        rustlook_core::Error::Invalid(m) | rustlook_core::Error::NotFound(m) => Error::Invalid(m),
    }
}

/// One per line, without repeating any.
pub(crate) fn categories_to_db(v: &[String]) -> String {
    let mut seen = std::collections::HashSet::new();
    let flat = v.iter().map(|c| c.replace(['\r', '\n'], " ").trim().to_string());
    let once: Vec<String> = flat.filter(|c| seen.insert(c.to_lowercase())).collect();
    lines(&once)
}

/// JSON, without the empty ones.
pub(crate) fn custom_to_db(v: &[CustomField]) -> String {
    let v: Vec<CustomField> = v
        .iter()
        .map(|f| CustomField {
            label: f.label.replace(['\r', '\n'], " ").trim().into(),
            value: f.value.trim().into(),
        })
        .filter(|f| !f.value.is_empty())
        .collect();
    serde_json::to_string(&v).unwrap_or_else(|_| "[]".into())
}

pub(crate) fn lines(v: &[String]) -> String {
    v.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

pub(crate) fn split(s: String) -> Vec<String> {
    s.lines().map(str::to_string).collect()
}

/// New UID if it comes empty (`<32 hex>@rustlook`).
pub(crate) const UID_SQL: &str =
    "CASE WHEN ?1 = '' THEN lower(hex(randomblob(16))) || '@rustlook' ELSE ?1 END";

pub(crate) const EVENT_SELECT: &str = "SELECT id, calendar_id, uid, summary, description, location,
    start_at, end_at, all_day, rrule, reminder FROM events";

pub(crate) fn row_to_event(r: &Row) -> rusqlite::Result<Result<Event>> {
    let (start, end): (String, String) = (r.get(6)?, r.get(7)?);
    let (start, end) = match (parse_ts(start), parse_ts(end)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Ok(Err(e)),
    };
    Ok(Ok(Event {
        id: r.get(0)?,
        event: NewEvent {
            calendar_id: r.get(1)?,
            uid: r.get(2)?,
            summary: r.get(3)?,
            description: r.get(4)?,
            location: r.get(5)?,
            start,
            end,
            all_day: r.get(8)?,
            rrule: r.get(9)?,
            reminder: reminders::from_db(r.get(10)?),
        },
    }))
}

pub(crate) const CONTACT_SELECT: &str =
    "SELECT id, address_book_id, uid, full_name, emails, phones,
    organization, notes, categories, custom FROM contacts";

pub(crate) fn row_to_contact(r: &Row) -> rusqlite::Result<Contact> {
    Ok(Contact {
        id: r.get(0)?,
        contact: NewContact {
            address_book_id: r.get(1)?,
            uid: r.get(2)?,
            full_name: r.get(3)?,
            emails: split(r.get(4)?),
            phones: split(r.get(5)?),
            organization: r.get(6)?,
            notes: r.get(7)?,
            categories: split(r.get::<_, Option<String>>(8)?.unwrap_or_default()),
            custom: serde_json::from_str(&r.get::<_, String>(9)?).unwrap_or_default(),
        },
    })
}

const CALENDAR_SELECT: &str = "SELECT id, name, color, account_id, remote_id, dav_account_id,
    has_events, has_tasks FROM calendars";

pub(crate) fn row_to_calendar(r: &Row) -> rusqlite::Result<Calendar> {
    Ok(Calendar {
        id: r.get(0)?,
        calendar: NewCalendar {
            name: r.get(1)?,
            color: r.get(2)?,
            account_id: r.get(3)?,
            remote_id: r.get(4)?,
        },
        dav_account_id: r.get(5)?,
        events: r.get(6)?,
        tasks: r.get(7)?,
    })
}

pub(crate) fn conflict(e: rusqlite::Error, what: &str) -> Error {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::ConstraintViolation) => Error::Conflict(what.into()),
        _ => e.into(),
    }
}

impl Store {
    // ---------- Calendars ----------

    pub fn calendars(&self) -> Result<Vec<Calendar>> {
        let mut st = self.conn.prepare(&format!("{CALENDAR_SELECT} ORDER BY id"))?;
        let rows = st.query_map([], row_to_calendar)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn calendar(&self, id: i64) -> Result<Calendar> {
        self.conn
            .query_row(&format!("{CALENDAR_SELECT} WHERE id = ?1"), [id], row_to_calendar)
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn add_calendar(&self, c: &NewCalendar) -> Result<Calendar> {
        if c.name.trim().is_empty() {
            return Err(Error::Invalid(tr("the calendar needs a name").into()));
        }
        if let Some(color) = &c.color
            && !(color.len() == 7
                && color.starts_with('#')
                && color[1..].chars().all(|ch| ch.is_ascii_hexdigit()))
        {
            return Err(Error::Invalid(tr("the colour must be #rrggbb").into()));
        }
        self.conn.execute(
            "INSERT INTO calendars (name, color, account_id, remote_id) VALUES (?1, ?2, ?3, ?4)",
            params![c.name.trim(), c.color, c.account_id, c.remote_id],
        )?;
        self.calendar(self.conn.last_insert_rowid())
    }

    /// Deletes the calendar and its events.
    pub fn delete_calendar(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM calendars WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    // ---------- Events ----------

    pub fn event(&self, id: i64) -> Result<Event> {
        self.conn
            .query_row(&format!("{EVENT_SELECT} WHERE id = ?1"), [id], row_to_event)
            .optional()?
            .ok_or(Error::NotFound)?
    }

    /// Task lists do not take events.
    fn check_event_calendar(&self, calendar_id: i64) -> Result<()> {
        if !self.calendar(calendar_id)?.events {
            return Err(Error::Invalid(tr("that calendar does not accept events").into()));
        }
        Ok(())
    }

    pub fn add_event(&self, e: &NewEvent) -> Result<Event> {
        e.validate().map_err(invalid)?;
        self.check_event_calendar(e.calendar_id)?;
        self.conn
            .execute(
                &format!(
                    "INSERT INTO events (uid, calendar_id, summary, description, location,
                     start_at, end_at, all_day, rrule, reminder, dirty)
                     VALUES ({UID_SQL}, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1)"
                ),
                params![
                    e.uid.trim(),
                    e.calendar_id,
                    e.summary.trim(),
                    e.description,
                    e.location.trim(),
                    ts(e.start),
                    ts(e.end),
                    e.all_day,
                    e.rrule.as_deref().map(str::trim).filter(|r| !r.is_empty()),
                    reminders::to_db(e.reminder),
                ],
            )
            .map_err(|err| conflict(err, &trf!("event {}", e.uid)))?;
        self.pim_changed();
        self.event(self.conn.last_insert_rowid())
    }

    pub fn update_event(&self, id: i64, e: &NewEvent) -> Result<Event> {
        e.validate().map_err(invalid)?;
        let old = self.event(id)?;
        // Changing calendar: on the server that means deleting from the old one and creating in the
        // new one.
        if old.event.calendar_id != e.calendar_id {
            self.check_event_calendar(e.calendar_id)?;
            self.tombstone(DavCollection::Calendar, id)?;
            self.conn.execute("UPDATE events SET href = NULL, etag = NULL WHERE id = ?1", [id])?;
        }
        self.note_change(DavCollection::Calendar, id)?;
        let uid = if e.uid.trim().is_empty() { old.event.uid } else { e.uid.trim().to_string() };
        self.conn
            .execute(
                "UPDATE events SET calendar_id = ?2, uid = ?3, summary = ?4, description = ?5,
                 location = ?6, start_at = ?7, end_at = ?8, all_day = ?9, rrule = ?10, reminder = ?11,
                 dirty = 1
                 WHERE id = ?1",
                params![
                    id,
                    e.calendar_id,
                    uid,
                    e.summary.trim(),
                    e.description,
                    e.location.trim(),
                    ts(e.start),
                    ts(e.end),
                    e.all_day,
                    e.rrule.as_deref().map(str::trim).filter(|r| !r.is_empty()),
                    reminders::to_db(e.reminder),
                ],
            )
            .map_err(|err| conflict(err, &trf!("event {uid}", uid = uid)))?;
        self.pim_changed();
        self.event(id)
    }

    pub fn delete_event(&self, id: i64) -> Result<()> {
        self.tombstone(DavCollection::Calendar, id)?;
        match self.conn.execute("DELETE FROM events WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Events that overlap `[from, to)`. Recurring ones are returned whenever they start before
    /// `to`: their `rrule` must be expanded to see whether they fall inside.
    pub fn events_between(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        calendar_id: Option<i64>,
    ) -> Result<Vec<Event>> {
        let mut st = self.conn.prepare(&format!(
            "{EVENT_SELECT} WHERE start_at < ?2
               AND (end_at > ?1 OR (start_at = end_at AND start_at >= ?1) OR rrule IS NOT NULL)
               AND (?3 IS NULL OR calendar_id = ?3)
             ORDER BY start_at, id"
        ))?;
        let rows = st.query_map(params![ts(from), ts(to), calendar_id], row_to_event)?;
        rows.map(|r| r.map_err(Error::from).and_then(|x| x)).collect()
    }

    // ---------- Contacts ----------

    pub fn address_books(&self) -> Result<Vec<AddressBook>> {
        let mut st = self.conn.prepare(
            "SELECT id, name, account_id, remote_id, dav_account_id FROM address_books ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(AddressBook {
                id: r.get(0)?,
                name: r.get(1)?,
                account_id: r.get(2)?,
                remote_id: r.get(3)?,
                dav_account_id: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_address_book(
        &self,
        name: &str,
        account_id: Option<i64>,
        remote_id: Option<&str>,
    ) -> Result<AddressBook> {
        if name.trim().is_empty() {
            return Err(Error::Invalid(tr("the address book needs a name").into()));
        }
        self.conn.execute(
            "INSERT INTO address_books (name, account_id, remote_id) VALUES (?1, ?2, ?3)",
            params![name.trim(), account_id, remote_id],
        )?;
        let id = self.conn.last_insert_rowid();
        self.address_books()?.into_iter().find(|b| b.id == id).ok_or(Error::NotFound)
    }

    pub fn contact(&self, id: i64) -> Result<Contact> {
        self.conn
            .query_row(&format!("{CONTACT_SELECT} WHERE id = ?1"), [id], row_to_contact)
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn add_contact(&self, c: &NewContact) -> Result<Contact> {
        c.validate().map_err(invalid)?;
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM address_books WHERE id = ?1)",
            [c.address_book_id],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(Error::NotFound);
        }
        self.conn
            .execute(
                &format!(
                    "INSERT INTO contacts (uid, address_book_id, full_name, emails, phones,
                     organization, notes, categories, custom, dirty)
                     VALUES ({UID_SQL}, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1)"
                ),
                params![
                    c.uid.trim(),
                    c.address_book_id,
                    c.full_name.trim(),
                    lines(&c.emails),
                    lines(&c.phones),
                    c.organization.trim(),
                    c.notes,
                    categories_to_db(&c.categories),
                    custom_to_db(&c.custom),
                ],
            )
            .map_err(|e| conflict(e, &trf!("contact {}", c.uid)))?;
        self.pim_changed();
        self.contact(self.conn.last_insert_rowid())
    }

    pub fn update_contact(&self, id: i64, c: &NewContact) -> Result<Contact> {
        c.validate().map_err(invalid)?;
        let old = self.contact(id)?;
        if old.contact.address_book_id != c.address_book_id {
            self.tombstone(DavCollection::AddressBook, id)?;
            self.conn
                .execute("UPDATE contacts SET href = NULL, etag = NULL WHERE id = ?1", [id])?;
        }
        self.note_change(DavCollection::AddressBook, id)?;
        let uid = if c.uid.trim().is_empty() { old.contact.uid } else { c.uid.trim().to_string() };
        self.conn
            .execute(
                "UPDATE contacts SET address_book_id = ?2, uid = ?3, full_name = ?4, emails = ?5,
                 phones = ?6, organization = ?7, notes = ?8,
                 categories = CASE WHEN ?9 = '' THEN substr(categories, 1, 0) ELSE ?9 END,
                 custom = ?10, dirty = 1 WHERE id = ?1",
                params![
                    id,
                    c.address_book_id,
                    uid,
                    c.full_name.trim(),
                    lines(&c.emails),
                    lines(&c.phones),
                    c.organization.trim(),
                    c.notes,
                    categories_to_db(&c.categories),
                    custom_to_db(&c.custom),
                ],
            )
            .map_err(|e| conflict(e, &trf!("contact {uid}", uid = uid)))?;
        self.pim_changed();
        self.contact(id)
    }

    pub fn delete_contact(&self, id: i64) -> Result<()> {
        self.tombstone(DavCollection::AddressBook, id)?;
        match self.conn.execute("DELETE FROM contacts WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Is there any contact with this address?
    pub fn contact_exists(&self, email: &str) -> Result<bool> {
        let email = email.trim().to_lowercase();
        if email.is_empty() {
            return Ok(false);
        }
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM contacts
             WHERE instr(char(10) || lower(emails) || char(10), char(10) || ?1 || char(10)) > 0",
            [email],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Name and addresses of every contact that has any.
    pub fn contact_emails(&self) -> Result<Vec<(String, Vec<String>)>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT full_name, emails FROM contacts WHERE emails <> ''")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, split(r.get(1)?))))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Contacts whose name, email, organisation or categories contain `query` (case-insensitive). Empty: all.
    /// Sorted by name; at most `limit`.
    pub fn search_contacts(&self, query: &str, limit: usize) -> Result<Vec<Contact>> {
        let pattern = format!(
            "%{}%",
            query.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
        );
        let mut st = self.conn.prepare(&format!(
            "{CONTACT_SELECT} WHERE full_name LIKE ?1 ESCAPE '\\' OR emails LIKE ?1 ESCAPE '\\'
               OR organization LIKE ?1 ESCAPE '\\' OR categories LIKE ?1 ESCAPE '\\'
             ORDER BY full_name COLLATE NOCASE, id LIMIT ?2"
        ))?;
        let rows = st.query_map(params![pattern, limit as i64], row_to_contact)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
