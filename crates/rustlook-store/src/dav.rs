// SPDX-License-Identifier: GPL-3.0-or-later
//! Estado de sincronización CalDAV/CardDAV: cuentas, colecciones, `href`/`etag`,
//! cambios pendientes de subir (`dirty`) y borrados pendientes (`dav_deleted`).

use crate::{Error, Result, Store};
use chrono::SecondsFormat;
use rusqlite::{OptionalExtension, params};
use rustlook_core::{DavAccount, NewContact, NewEvent, NewTask};

/// Tipo de colección remota.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DavCollection {
    Calendar,
    AddressBook,
    /// Tareas de un calendario: misma colección que `Calendar`, otra tabla.
    Tasks,
}

impl DavCollection {
    fn table(self) -> &'static str {
        match self {
            Self::Calendar | Self::Tasks => "calendars",
            Self::AddressBook => "address_books",
        }
    }
    fn items(self) -> &'static str {
        match self {
            Self::Calendar => "events",
            Self::AddressBook => "contacts",
            Self::Tasks => "tasks",
        }
    }
    fn fk(self) -> &'static str {
        match self {
            Self::Calendar | Self::Tasks => "calendar_id",
            Self::AddressBook => "address_book_id",
        }
    }
    fn kind(self) -> &'static str {
        match self {
            Self::Calendar | Self::Tasks => "calendar",
            Self::AddressBook => "addressbook",
        }
    }
}

/// Un evento o contacto visto desde la sincronización.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncItem {
    pub id: i64,
    pub uid: String,
    pub href: Option<String>,
    pub etag: Option<String>,
    pub dirty: bool,
}

/// Recurso borrado aquí que falta borrar en el servidor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tombstone {
    pub id: i64,
    pub href: String,
    pub etag: Option<String>,
}

impl Store {
    /// Si el elemento ya estaba en el servidor, apunta que hay que borrarlo allí.
    pub(crate) fn tombstone(&self, table: &str, kind: &str, id: i64) -> Result<()> {
        let fk = if table == "contacts" { "address_book_id" } else { "calendar_id" };
        self.conn.execute(
            &format!(
                "INSERT INTO dav_deleted (kind, collection_id, href, etag)
                 SELECT ?2, {fk}, href, etag FROM {table} WHERE id = ?1 AND href IS NOT NULL"
            ),
            params![id, kind],
        )?;
        Ok(())
    }

    // ---------- Cuentas ----------

    pub fn add_dav_account(&self, name: &str, url: &str, username: &str) -> Result<DavAccount> {
        self.add_dav_account_for(name, url, username, None)
    }

    /// Alta con la cuenta de correo cuyo token OAuth se usa para entrar.
    pub fn add_dav_account_for(
        &self,
        name: &str,
        url: &str,
        username: &str,
        mail_account_id: Option<i64>,
    ) -> Result<DavAccount> {
        if url.trim().is_empty() {
            return Err(Error::Invalid("falta la dirección del servidor".into()));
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

    /// Borra la cuenta con sus calendarios, libretas y lo que contienen (solo aquí).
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

    pub fn set_dav_last_sync(&self, id: i64, at: chrono::DateTime<chrono::Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE dav_accounts SET last_sync = ?2 WHERE id = ?1",
            params![id, at.to_rfc3339_opts(SecondsFormat::Secs, true)],
        )?;
        Ok(())
    }

    // ---------- Colecciones ----------

    /// Colecciones locales de una cuenta: `(id, url remota)`.
    pub fn dav_collections(&self, c: DavCollection, account: i64) -> Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT id, remote_id FROM {} WHERE dav_account_id = ?1 ORDER BY id",
            c.table()
        ))?;
        let rows = st.query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Crea la colección local para una remota, o devuelve la que ya hay.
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
        let name = if name.trim().is_empty() { "Sin nombre" } else { name.trim() };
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

    /// Qué admite un calendario remoto (eventos, tareas), según el servidor.
    pub fn set_calendar_components(&self, id: i64, events: bool, tasks: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE calendars SET has_events = ?2, has_tasks = ?3 WHERE id = ?1",
            params![id, events, tasks],
        )?;
        Ok(())
    }

    /// Borra una colección que ya no está en el servidor.
    pub fn delete_dav_collection(&self, c: DavCollection, id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM dav_deleted WHERE kind = ?1 AND collection_id = ?2",
            params![c.kind(), id],
        )?;
        self.conn.execute(&format!("DELETE FROM {} WHERE id = ?1", c.table()), [id])?;
        Ok(())
    }

    // ---------- Elementos ----------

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

    /// Tras subirlo: guarda dónde está y su versión, y lo marca como limpio.
    pub fn mark_synced(
        &self,
        c: DavCollection,
        id: i64,
        href: &str,
        etag: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE {} SET href = ?2, etag = ?3, dirty = 0 WHERE id = ?1", c.items()),
            params![id, href, etag],
        )?;
        Ok(())
    }

    /// Borra aquí algo que ya no está en el servidor (sin apuntarlo para borrar allí).
    pub fn delete_synced(&self, c: DavCollection, id: i64) -> Result<()> {
        self.conn.execute(&format!("DELETE FROM {} WHERE id = ?1", c.items()), [id])?;
        Ok(())
    }

    pub fn tombstones(&self, c: DavCollection, collection: i64) -> Result<Vec<Tombstone>> {
        let mut st = self.conn.prepare(
            "SELECT id, href, etag FROM dav_deleted WHERE kind = ?1 AND collection_id = ?2 ORDER BY id",
        )?;
        let rows = st.query_map(params![c.kind(), collection], |r| {
            Ok(Tombstone { id: r.get(0)?, href: r.get(1)?, etag: r.get(2)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn remove_tombstone(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM dav_deleted WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Guarda un evento bajado del servidor: busca por `href` y si no por UID.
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
        ];
        if id.is_some() {
            self.conn.execute(
                "UPDATE events SET calendar_id = ?2, uid = ?3, summary = ?4, description = ?5,
                 location = ?6, start_at = ?7, end_at = ?8, all_day = ?9, rrule = ?10,
                 href = ?11, etag = ?12, dirty = 0 WHERE id = ?1",
                p,
            )?;
            Ok(id.unwrap_or_default())
        } else {
            self.conn.execute(
                "INSERT INTO events (id, calendar_id, uid, summary, description, location,
                 start_at, end_at, all_day, rrule, href, etag, dirty)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0)",
                p,
            )?;
            Ok(self.conn.last_insert_rowid())
        }
    }

    /// Guarda un contacto bajado del servidor: busca por `href` y si no por UID.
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
        ];
        if id.is_some() {
            self.conn.execute(
                "UPDATE contacts SET address_book_id = ?2, uid = ?3, full_name = ?4, emails = ?5,
                 phones = ?6, organization = ?7, notes = ?8, href = ?9, etag = ?10, dirty = 0
                 WHERE id = ?1",
                p,
            )?;
            Ok(id.unwrap_or_default())
        } else {
            self.conn.execute(
                "INSERT INTO contacts (id, address_book_id, uid, full_name, emails, phones,
                 organization, notes, href, etag, dirty)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0)",
                p,
            )?;
            Ok(self.conn.last_insert_rowid())
        }
    }

    /// Guarda una tarea bajada del servidor: busca por `href` y si no por UID.
    pub fn upsert_remote_task(&self, href: &str, etag: Option<&str>, t: &NewTask) -> Result<i64> {
        let id = self.find_remote(DavCollection::Tasks, t.calendar_id, href, &t.uid)?;
        self.save_task(id, t, Some((href, etag)))
    }

    fn find_remote(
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
