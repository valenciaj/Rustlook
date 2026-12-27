// SPDX-License-Identifier: GPL-3.0-or-later
//! CalDAV/CardDAV sync state: accounts, collections, `href`/`etag`, changes pending upload
//! (`dirty`) and pending deletions (`dav_deleted`).

use crate::pim::{categories_to_db, custom_to_db};
use crate::{Error, Result, Store};
use chrono::SecondsFormat;
use rusqlite::{OptionalExtension, params};
use rustlook_core::{DavAccount, NewContact, NewEvent, NewTask};
use rustlook_i18n::tr;

/// Kind of remote collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DavCollection {
    Calendar,
    AddressBook,
    /// Tasks of a calendar: same collection as `Calendar`, different table.
    Tasks,
}

impl DavCollection {
    pub(crate) fn table(self) -> &'static str {
        match self {
            Self::Calendar | Self::Tasks => "calendars",
            Self::AddressBook => "address_books",
        }
    }
    pub(crate) fn items(self) -> &'static str {
        match self {
            Self::Calendar => "events",
            Self::AddressBook => "contacts",
            Self::Tasks => "tasks",
        }
    }
    pub(crate) fn fk(self) -> &'static str {
        match self {
            Self::Calendar | Self::Tasks => "calendar_id",
            Self::AddressBook => "address_book_id",
        }
    }
    pub(crate) fn kind(self) -> &'static str {
        match self {
            Self::Calendar | Self::Tasks => "calendar",
            Self::AddressBook => "addressbook",
        }
    }
}

/// State of a remote collection, to know whether it has changed and ask only for that.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectionState {
    /// Changes with every change in the collection (CTag).
    pub version: Option<String>,
    /// Where to continue from (sync-token).
    pub token: Option<String>,
}

/// An event or contact as seen by the sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncItem {
    pub id: i64,
    pub uid: String,
    pub href: Option<String>,
    pub etag: Option<String>,
    pub dirty: bool,
}

/// Resource deleted here that still has to be deleted on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tombstone {
    pub id: i64,
    pub href: String,
    pub etag: Option<String>,
    /// The item as it was on the server (JSON).
    pub base: Option<serde_json::Value>,
}

impl Store {
    /// If the item was already on the server, records that it must be deleted there.
    pub(crate) fn tombstone(&self, c: DavCollection, id: i64) -> Result<()> {
        let now = self.item_json(c, id)?.to_string();
        self.conn.execute(
            &format!(
                "INSERT INTO dav_deleted (kind, collection_id, href, etag, base)
                 SELECT ?2, {}, href, etag, CASE WHEN dirty THEN base ELSE ?3 END
                 FROM {} WHERE id = ?1 AND href IS NOT NULL",
                c.fk(),
                c.items()
            ),
            params![id, c.kind(), now],
        )?;
        self.pim_changed();
        Ok(())
    }

    // ---------- Accounts ----------

    pub fn add_dav_account(&self, name: &str, url: &str, username: &str) -> Result<DavAccount> {
        self.add_dav_account_for(name, url, username, None)
    }

    /// Adds an account, with the mail account whose OAuth token is used to sign in.
    pub fn add_dav_account_for(
        &self,
        name: &str,
        url: &str,
        username: &str,
        mail_account_id: Option<i64>,
    ) -> Result<DavAccount> {
        if url.trim().is_empty() {
            return Err(Error::Invalid(tr("the server address is missing").into()));
        }
        let name = if name.trim().is_empty() { url.trim() } else { name.trim() };
        self.conn.execute(
            "INSERT INTO dav_accounts (name, url, username, mail_account_id)
             VALUES (?1, ?2, ?3, ?4)",
            params![name, url.trim(), username.trim(), mail_account_id],
        )?;
        self.dav_account(self.conn.last_insert_rowid())
    }

    pub fn dav_accounts(&self) -> Result<Vec<DavAccount>> {
        let mut st = self
            .conn
            .prepare("SELECT id, name, url, username, last_sync, mail_account_id FROM dav_accounts ORDER BY id")?;
        let rows = st.query_map([], |r| {
            Ok(DavAccount {
                id: r.get(0)?,
                name: r.get(1)?,
                url: r.get(2)?,
                username: r.get(3)?,
                last_sync: r.get(4)?,
                mail_account_id: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn dav_account(&self, id: i64) -> Result<DavAccount> {
        self.dav_accounts()?.into_iter().find(|a| a.id == id).ok_or(Error::NotFound)
    }

    /// Deletes the account with its calendars, address books and their contents (only here).
    pub fn delete_dav_account(&self, id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for c in [DavCollection::Calendar, DavCollection::AddressBook] {
            tx.execute(
                &format!(
                    "DELETE FROM dav_deleted WHERE kind = ?2 AND collection_id IN
                     (SELECT id FROM {} WHERE dav_account_id = ?1)",
                    c.table()
                ),
                params![id, c.kind()],
            )?;
            tx.execute(&format!("DELETE FROM {} WHERE dav_account_id = ?1", c.table()), [id])?;
        }
        let n = tx.execute("DELETE FROM dav_accounts WHERE id = ?1", [id])?;
        tx.commit()?;
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    /// Accounts with something changed or deleted here that the server does not have yet.
    pub fn dav_accounts_to_upload(&self) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT dav_account_id FROM calendars WHERE dav_account_id IS NOT NULL AND (
                 id IN (SELECT calendar_id FROM events WHERE dirty)
                 OR id IN (SELECT calendar_id FROM tasks WHERE dirty)
                 OR id IN (SELECT collection_id FROM dav_deleted WHERE kind = 'calendar'))
             UNION
             SELECT dav_account_id FROM address_books WHERE dav_account_id IS NOT NULL AND (
                 id IN (SELECT address_book_id FROM contacts WHERE dirty)
                 OR id IN (SELECT collection_id FROM dav_deleted WHERE kind = 'addressbook'))",
        )?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_dav_last_sync(&self, id: i64, at: chrono::DateTime<chrono::Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE dav_accounts SET last_sync = ?2 WHERE id = ?1",
            params![id, at.to_rfc3339_opts(SecondsFormat::Secs, true)],
        )?;
        Ok(())
    }

    // ---------- Collections ----------

    /// Local collections of an account: `(id, remote url)`.
    pub fn dav_collections(&self, c: DavCollection, account: i64) -> Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT id, remote_id FROM {} WHERE dav_account_id = ?1 ORDER BY id",
            c.table()
        ))?;
        let rows = st.query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Creates the local collection for a remote one, or returns the existing one.
    pub fn ensure_dav_collection(
        &self,
        c: DavCollection,
        account: i64,
        url: &str,
        name: &str,
        color: Option<&str>,
    ) -> Result<i64> {
        let found: Option<i64> = self
            .conn
            .query_row(
                &format!(
                    "SELECT id FROM {} WHERE dav_account_id = ?1 AND remote_id = ?2",
                    c.table()
                ),
                params![account, url],
                |r| r.get(0),
            )
            .optional()?;
        let name = if name.trim().is_empty() { tr("Unnamed") } else { name.trim() };
        if let Some(id) = found {
            self.conn.execute(
                &format!("UPDATE {} SET name = ?2 WHERE id = ?1", c.table()),
                params![id, name],
            )?;
            return Ok(id);
        }
        match c {
            DavCollection::Calendar | DavCollection::Tasks => self.conn.execute(
                "INSERT INTO calendars (name, color, remote_id, dav_account_id)
                 VALUES (?1, ?2, ?3, ?4)",
                params![name, color, url, account],
            )?,
            DavCollection::AddressBook => self.conn.execute(
                "INSERT INTO address_books (name, remote_id, dav_account_id) VALUES (?1, ?2, ?3)",
                params![name, url, account],
            )?,
        };
        Ok(self.conn.last_insert_rowid())
    }

    /// What a remote calendar accepts (events, tasks), according to the server.
    pub fn set_calendar_components(&self, id: i64, events: bool, tasks: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE calendars SET has_events = ?2, has_tasks = ?3 WHERE id = ?1",
            params![id, events, tasks],
        )?;
        Ok(())
    }

    /// Deletes a collection that is no longer on the server.
    pub fn delete_dav_collection(&self, c: DavCollection, id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM dav_deleted WHERE kind = ?1 AND collection_id = ?2",
            params![c.kind(), id],
        )?;
        self.conn.execute(&format!("DELETE FROM {} WHERE id = ?1", c.table()), [id])?;
        Ok(())
    }

    /// What the collection was like on the server at the end of the last sync.
    pub fn collection_state(&self, c: DavCollection, id: i64) -> Result<CollectionState> {
        Ok(self.conn.query_row(
            &format!("SELECT sync_version, sync_token FROM {} WHERE id = ?1", c.table()),
            [id],
            |r| Ok(CollectionState { version: r.get(0)?, token: r.get(1)? }),
        )?)
    }

    pub fn set_collection_state(
        &self,
        c: DavCollection,
        id: i64,
        state: &CollectionState,
    ) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE {} SET sync_version = ?2, sync_token = ?3 WHERE id = ?1", c.table()),
            params![id, state.version, state.token],
        )?;
        Ok(())
    }

    // ---------- Items ----------

    pub fn sync_items(&self, c: DavCollection, collection: i64) -> Result<Vec<SyncItem>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT id, uid, href, etag, dirty FROM {} WHERE {} = ?1 ORDER BY id",
            c.items(),
            c.fk()
        ))?;
        let rows = st.query_map([collection], |r| {
            Ok(SyncItem {
                id: r.get(0)?,
                uid: r.get(1)?,
                href: r.get(2)?,
                etag: r.get(3)?,
                dirty: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn tombstones(&self, c: DavCollection, collection: i64) -> Result<Vec<Tombstone>> {
        let mut st = self.conn.prepare(
            "SELECT id, href, etag, base FROM dav_deleted WHERE kind = ?1 AND collection_id = ?2 ORDER BY id",
        )?;
        let rows = st.query_map(params![c.kind(), collection], |r| {
            let base: Option<String> = r.get(3)?;
            Ok(Tombstone {
                id: r.get(0)?,
                href: r.get(1)?,
                etag: r.get(2)?,
                base: base.and_then(|b| serde_json::from_str(&b).ok()),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn remove_tombstone(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM dav_deleted WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Stores an event downloaded from the server: looks it up by `href`, then by UID. CalDAV
    /// cannot tell "do not notify" from "nothing said", so the former is kept if chosen here.
    pub fn upsert_remote_event(&self, href: &str, etag: Option<&str>, e: &NewEvent) -> Result<i64> {
        let id = self.find_remote(DavCollection::Calendar, e.calendar_id, href, &e.uid)?;
        let rrule = e.rrule.as_deref().map(str::trim).filter(|r| !r.is_empty());
        let p = params![
            id,
            e.calendar_id,
            e.uid.trim(),
            e.summary.trim(),
            e.description,
            e.location.trim(),
            e.start.to_rfc3339_opts(SecondsFormat::Secs, true),
            e.end.to_rfc3339_opts(SecondsFormat::Secs, true),
            e.all_day,
            rrule,
            href,
            etag,
            crate::reminders::to_db(e.reminder),
        ];
        if id.is_some() {
            self.conn.execute(
                "UPDATE events SET calendar_id = ?2, uid = ?3, summary = ?4, description = ?5,
                 location = ?6, start_at = ?7, end_at = ?8, all_day = ?9, rrule = ?10,
                 href = ?11, etag = ?12, dirty = 0,
                 reminder = CASE WHEN ?13 IS NULL AND reminder = 'none' THEN 'none' ELSE ?13 END
                 WHERE id = ?1",
                p,
            )?;
            Ok(id.unwrap_or_default())
        } else {
            self.conn.execute(
                "INSERT INTO events (id, calendar_id, uid, summary, description, location,
                 start_at, end_at, all_day, rrule, href, etag, reminder, dirty)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 0)",
                p,
            )?;
            Ok(self.conn.last_insert_rowid())
        }
    }

    /// The contact here that corresponds to one on the server.
    pub fn remote_contact(&self, book: i64, href: &str, uid: &str) -> Result<Option<NewContact>> {
        let id = self.find_remote(DavCollection::AddressBook, book, href, uid)?;
        id.map(|id| Ok(self.contact(id)?.contact)).transpose()
    }

    /// Stores a contact downloaded from the server: looks it up by `href`, then by UID.
    pub fn upsert_remote_contact(
        &self,
        href: &str,
        etag: Option<&str>,
        c: &NewContact,
    ) -> Result<i64> {
        let id = self.find_remote(DavCollection::AddressBook, c.address_book_id, href, &c.uid)?;
        let join = |v: &[String]| {
            v.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
        };
        let p = params![
            id,
            c.address_book_id,
            c.uid.trim(),
            c.full_name.trim(),
            join(&c.emails),
            join(&c.phones),
            c.organization.trim(),
            c.notes,
            href,
            etag,
            categories_to_db(&c.categories),
            custom_to_db(&c.custom),
        ];
        if id.is_some() {
            self.conn.execute(
                "UPDATE contacts SET address_book_id = ?2, uid = ?3, full_name = ?4, emails = ?5,
                 phones = ?6, organization = ?7, notes = ?8, href = ?9, etag = ?10,
                 categories = ?11, custom = ?12, dirty = 0 WHERE id = ?1",
                p,
            )?;
            Ok(id.unwrap_or_default())
        } else {
            self.conn.execute(
                "INSERT INTO contacts (id, address_book_id, uid, full_name, emails, phones,
                 organization, notes, href, etag, categories, custom, dirty)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0)",
                p,
            )?;
            Ok(self.conn.last_insert_rowid())
        }
    }

    /// Stores a task downloaded from the server: looks it up by `href`, then by UID.
    pub fn upsert_remote_task(&self, href: &str, etag: Option<&str>, t: &NewTask) -> Result<i64> {
        let id = self.find_remote(DavCollection::Tasks, t.calendar_id, href, &t.uid)?;
        self.save_task(id, t, Some((href, etag)))
    }

    pub(crate) fn find_remote(
        &self,
        c: DavCollection,
        collection: i64,
        href: &str,
        uid: &str,
    ) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT id FROM {} WHERE {} = ?1 AND (href = ?2 OR uid = ?3)
                     ORDER BY href = ?2 DESC LIMIT 1",
                    c.items(),
                    c.fk()
                ),
                params![collection, href, uid.trim()],
                |r| r.get(0),
            )
            .optional()?)
    }
}
