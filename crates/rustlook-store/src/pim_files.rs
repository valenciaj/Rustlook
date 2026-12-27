// SPDX-License-Identifier: GPL-3.0-or-later
//! Whole calendars and address books, to import them from files and export them.

use crate::pim::{
    CONTACT_SELECT, EVENT_SELECT, categories_to_db, custom_to_db, row_to_contact, row_to_event,
};
use crate::{Error, Result, Store};
use rustlook_core::{Contact, Event, NewContact, NewEvent, NewTask};
use std::collections::HashSet;
use std::fmt::Debug;

/// Result of adding many items.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BulkAdded {
    pub added: usize,
    /// They were already there: same UID, or everything else equal.
    pub existing: usize,
    /// Rejected (without a title, with an invalid recurrence...).
    pub failed: usize,
}

/// Items already stored, to recognise the repeated ones.
#[derive(Default)]
struct Known {
    uids: HashSet<String>,
    contents: HashSet<String>,
}

impl Known {
    /// `content`: the item without its UID. `false` if it was already there.
    fn insert(&mut self, uid: &str, content: &impl Debug) -> bool {
        let new_uid = uid.is_empty() || self.uids.insert(uid.to_string());
        let new_content = self.contents.insert(format!("{content:?}"));
        new_uid && new_content
    }
}

fn event_content(e: &NewEvent) -> NewEvent {
    NewEvent { uid: String::new(), ..e.clone() }
}

fn task_content(t: &NewTask) -> NewTask {
    NewTask { uid: String::new(), ..t.clone() }
}

/// Categories and custom fields go as they are stored, which is not always as they came.
fn contact_content(c: &NewContact) -> (NewContact, String, String) {
    let plain = NewContact { uid: String::new(), categories: vec![], custom: vec![], ..c.clone() };
    (plain, categories_to_db(&c.categories), custom_to_db(&c.custom))
}

impl Store {
    /// Events of a calendar (or of all of them), by start.
    pub fn events(&self, calendar_id: Option<i64>) -> Result<Vec<Event>> {
        let mut st = self.conn.prepare(&format!(
            "{EVENT_SELECT} WHERE ?1 IS NULL OR calendar_id = ?1 ORDER BY start_at, id"
        ))?;
        let rows = st.query_map([calendar_id], row_to_event)?;
        rows.map(|r| r.map_err(Error::from).and_then(|x| x)).collect()
    }

    /// Contacts of an address book (or of all of them), by name.
    pub fn contacts(&self, address_book_id: Option<i64>) -> Result<Vec<Contact>> {
        let mut st = self.conn.prepare(&format!(
            "{CONTACT_SELECT} WHERE ?1 IS NULL OR address_book_id = ?1
             ORDER BY full_name COLLATE NOCASE, id"
        ))?;
        let rows = st.query_map([address_book_id], row_to_contact)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds events and tasks to a calendar, except those it already has. All or nothing if the
    /// database fails.
    pub fn import_calendar(
        &self,
        calendar_id: i64,
        events: &[NewEvent],
        tasks: &[NewTask],
    ) -> Result<(BulkAdded, BulkAdded)> {
        self.calendar(calendar_id)?;
        let tx = self.conn.unchecked_transaction()?;
        let mut known = Known::default();
        for e in self.events(Some(calendar_id))? {
            known.insert(&e.event.uid, &event_content(&e.event));
        }
        let new_events = add_all(events, |e| {
            let e = NewEvent { calendar_id, ..e.clone() };
            if !known.insert(&e.uid, &event_content(&e)) {
                return Ok(false);
            }
            self.add_event(&e).map(|_| true)
        })?;
        let mut known = Known::default();
        let filter = crate::TaskFilter { calendar_id: Some(calendar_id), include_closed: true };
        for t in self.tasks(filter)? {
            known.insert(&t.task.uid, &task_content(&t.task));
        }
        let new_tasks = add_all(tasks, |t| {
            let t = NewTask { calendar_id, ..t.clone() };
            if !known.insert(&t.uid, &task_content(&t)) {
                return Ok(false);
            }
            self.import_task(&t).map(|_| true)
        })?;
        tx.commit()?;
        Ok((new_events, new_tasks))
    }

    /// Adds contacts, each with its picture, to an address book, except those it already has.
    pub fn import_contacts(
        &self,
        address_book_id: i64,
        contacts: &[(NewContact, Option<Vec<u8>>)],
    ) -> Result<BulkAdded> {
        if !self.address_books()?.iter().any(|b| b.id == address_book_id) {
            return Err(Error::NotFound);
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut known = Known::default();
        for c in self.contacts(Some(address_book_id))? {
            known.insert(&c.contact.uid, &contact_content(&c.contact));
        }
        let added = add_all(contacts, |(c, photo)| {
            let c = NewContact { address_book_id, ..c.clone() };
            if !known.insert(&c.uid, &contact_content(&c)) {
                return Ok(false);
            }
            let id = self.add_contact(&c)?.id;
            if photo.is_some() {
                self.set_contact_photo(id, photo.as_deref())?;
            }
            Ok(true)
        })?;
        tx.commit()?;
        Ok(added)
    }
}

/// `add` returns whether the item was new. Only the errors of the item itself are skipped.
fn add_all<T>(items: &[T], mut add: impl FnMut(&T) -> Result<bool>) -> Result<BulkAdded> {
    let mut out = BulkAdded::default();
    for item in items {
        match add(item) {
            Ok(true) => out.added += 1,
            Ok(false) => out.existing += 1,
            Err(Error::Invalid(_) | Error::Conflict(_)) => out.failed += 1,
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}
