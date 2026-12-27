// SPDX-License-Identifier: GPL-3.0-or-later
//! Items changed both here and on the server: what each side started from (`base`), storing the
//! merge, and the clashes waiting to be reviewed.

use crate::pim::{parse_ts, ts};
use crate::{DavCollection, Error, Result, Store};
use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use rustlook_core::merge::{merge, rebase, same_content};
use rustlook_core::{
    ConflictField, ConflictPolicy, Contact, Event, ItemKind, NewContact, NewEvent, NewTask,
    SyncConflict, Task,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// What happened with an item downloaded from the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    /// Stored as it came.
    Stored,
    /// There were changes here. `pending`: the result has to be uploaded. `clash`: both sides had
    /// changed the same, and the version not in use is waiting to be reviewed.
    Merged { pending: bool, clash: bool },
    /// It has just been deleted here: ignored.
    Deleted,
}

/// What happened with an item that is no longer on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    Deleted,
    /// It has changes not uploaded yet: it stays, to be created there again.
    Kept,
}

fn json(v: impl serde::Serialize) -> Result<Value> {
    serde_json::to_value(v).map_err(|e| Error::Corrupt(e.to_string()))
}

fn parse<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|e| Error::Corrupt(e.to_string()))
}

fn parse_text<T: DeserializeOwned>(s: &str) -> Result<T> {
    serde_json::from_str(s).map_err(|e| Error::Corrupt(e.to_string()))
}

fn item_kind(c: DavCollection) -> ItemKind {
    match c {
        DavCollection::Calendar => ItemKind::Event,
        DavCollection::Tasks => ItemKind::Task,
        DavCollection::AddressBook => ItemKind::Contact,
    }
}

fn collection(k: ItemKind) -> DavCollection {
    match k {
        ItemKind::Event => DavCollection::Calendar,
        ItemKind::Task => DavCollection::Tasks,
        ItemKind::Contact => DavCollection::AddressBook,
    }
}

fn kind_db(k: ItemKind) -> &'static str {
    match k {
        ItemKind::Event => "event",
        ItemKind::Task => "task",
        ItemKind::Contact => "contact",
    }
}

fn kind_from_db(s: &str) -> Result<ItemKind> {
    match s {
        "event" => Ok(ItemKind::Event),
        "task" => Ok(ItemKind::Task),
        "contact" => Ok(ItemKind::Contact),
        s => Err(Error::Corrupt(s.into())),
    }
}

struct Row {
    id: i64,
    kind: ItemKind,
    item_id: i64,
    fields: Vec<String>,
    other: Value,
    kept_local: bool,
    created_at: DateTime<Utc>,
}

impl Store {
    /// The event, task or contact as JSON (`NewEvent`, `NewTask`, `NewContact`).
    pub fn item_json(&self, c: DavCollection, id: i64) -> Result<Value> {
        match c {
            DavCollection::Calendar => json(self.event(id)?.event),
            DavCollection::Tasks => json(self.stored_task(id)?.task),
            DavCollection::AddressBook => json(self.contact(id)?.contact),
        }
    }

    /// Call just before changing an item here: records when, and what the server has if this is
    /// the first change since the last sync.
    pub(crate) fn note_change(&self, c: DavCollection, id: i64) -> Result<()> {
        let now = self.item_json(c, id)?.to_string();
        self.conn.execute(
            &format!(
                "UPDATE {} SET changed_at = ?3, base = CASE WHEN href IS NULL THEN NULL
                 WHEN dirty THEN base ELSE ?2 END WHERE id = ?1",
                c.items()
            ),
            params![id, now, ts(Utc::now())],
        )?;
        Ok(())
    }

    /// After uploading `uploaded`: stores where it is and its version. If it was changed again in
    /// the meantime, that change stays pending; if it was deleted or moved, what was uploaded is
    /// deleted there on the next sync.
    pub fn mark_uploaded(
        &self,
        c: DavCollection,
        collection_id: i64,
        id: i64,
        href: &str,
        etag: Option<&str>,
        uploaded: &Value,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let now = match self.item_json(c, id) {
            Err(Error::NotFound) => None,
            r => Some(r?).filter(|v| v[c.fk()] == collection_id),
        };
        if let Some(now) = now {
            let base = (now != *uploaded).then(|| uploaded.to_string());
            tx.execute(
                &format!(
                    "UPDATE {} SET href = ?2, etag = ?3, dirty = ?4 IS NOT NULL, base = ?4
                     WHERE id = ?1",
                    c.items()
                ),
                params![id, href, etag, base],
            )?;
        } else {
            tx.execute(
                "DELETE FROM dav_deleted WHERE kind = ?1 AND collection_id = ?2 AND href = ?3",
                params![c.kind(), collection_id, href],
            )?;
            tx.execute(
                "INSERT INTO dav_deleted (kind, collection_id, href, etag, base)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![c.kind(), collection_id, href, etag, uploaded.to_string()],
            )?;
        }
        Ok(tx.commit()?)
    }

    /// Something that is no longer on the server. It is deleted here too, unless it has changes
    /// not uploaded yet.
    pub fn gone_remotely(&self, c: DavCollection, id: i64) -> Result<Gone> {
        let table = c.items();
        let n =
            self.conn.execute(&format!("DELETE FROM {table} WHERE id = ?1 AND dirty = 0"), [id])?;
        if n > 0 {
            return Ok(Gone::Deleted);
        }
        self.conn.execute(
            &format!("UPDATE {table} SET href = NULL, etag = NULL, base = NULL WHERE id = ?1"),
            [id],
        )?;
        Ok(Gone::Kept)
    }

    /// Stores an item downloaded from the server (`remote`, as in `item_json`), merging it with
    /// the changes made here since the last sync. `modified`: when it changed there.
    pub fn save_remote(
        &self,
        c: DavCollection,
        href: &str,
        etag: Option<&str>,
        remote: &Value,
        modified: Option<DateTime<Utc>>,
        policy: ConflictPolicy,
    ) -> Result<Saved> {
        let tx = self.conn.unchecked_transaction()?;
        let collection_id = remote[c.fk()].as_i64().ok_or(Error::NotFound)?;
        let deleted: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM dav_deleted
             WHERE kind = ?1 AND collection_id = ?2 AND href = ?3)",
            params![c.kind(), collection_id, href],
            |r| r.get(0),
        )?;
        if deleted {
            return Ok(Saved::Deleted);
        }
        let uid = remote["uid"].as_str().unwrap_or_default();
        let changed = match self.find_remote(c, collection_id, href, uid)? {
            Some(id) => tx
                .query_row(
                    &format!(
                        "SELECT id, base, changed_at FROM {} WHERE id = ?1 AND dirty = 1",
                        c.items()
                    ),
                    [id],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()?,
            None => None,
        };
        let Some((id, base, changed_at)) = changed else {
            self.upsert_remote(c, href, etag, remote.clone())?;
            tx.commit()?;
            return Ok(Saved::Stored);
        };

        let kind = item_kind(c);
        let base: Option<Value> = base.as_deref().map(parse_text).transpose()?;
        let local = self.item_json(c, id)?;
        let here = changed_at.map(parse_ts).transpose()?;
        let prefer_local = policy.prefers_local(here, modified);
        let merged = merge(kind, base.as_ref(), &local, remote, prefer_local);
        self.upsert_remote(c, href, etag, merged.value.clone())?;
        let pending = !same_content(&merged.value, remote);
        if pending {
            tx.execute(
                &format!("UPDATE {} SET dirty = 1, base = ?2 WHERE id = ?1", c.items()),
                params![id, remote.to_string()],
            )?;
        }
        let clash = !merged.clashes.is_empty();
        if clash {
            let other = if prefer_local { remote } else { &local };
            tx.execute(
                "INSERT INTO sync_conflicts (kind, item_id, fields, other, kept_local, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    kind_db(kind),
                    id,
                    json(&merged.clashes)?.to_string(),
                    other.to_string(),
                    prefer_local,
                    ts(Utc::now()),
                ],
            )?;
        }
        tx.commit()?;
        Ok(Saved::Merged { pending, clash })
    }

    /// Id of the item stored from `href`, or with the same UID.
    pub fn remote_id(&self, c: DavCollection, href: &str, data: &Value) -> Result<Option<i64>> {
        let collection_id = data[c.fk()].as_i64().ok_or(Error::NotFound)?;
        self.find_remote(c, collection_id, href, data["uid"].as_str().unwrap_or_default())
    }

    fn upsert_remote(
        &self,
        c: DavCollection,
        href: &str,
        etag: Option<&str>,
        v: Value,
    ) -> Result<i64> {
        match c {
            DavCollection::Calendar => self.upsert_remote_event(href, etag, &parse(v)?),
            DavCollection::Tasks => self.upsert_remote_task(href, etag, &parse(v)?),
            DavCollection::AddressBook => self.upsert_remote_contact(href, etag, &parse(v)?),
        }
    }

    // ---------- Saving a form ----------
    // `original` is the item as the form showed it: if a sync changed it since then, only what
    // was edited in the form is written.

    pub fn save_event_form(&self, id: i64, original: &NewEvent, e: &NewEvent) -> Result<Event> {
        let e: NewEvent = self.rebased(DavCollection::Calendar, id, json(original)?, json(e)?)?;
        self.update_event(id, &e)
    }

    pub fn save_task_form(&self, id: i64, original: &NewTask, t: &NewTask) -> Result<Task> {
        let t: NewTask = self.rebased(DavCollection::Tasks, id, json(original)?, json(t)?)?;
        self.update_task(id, &t)
    }

    pub fn save_contact_form(
        &self,
        id: i64,
        original: &NewContact,
        c: &NewContact,
    ) -> Result<Contact> {
        let c: NewContact =
            self.rebased(DavCollection::AddressBook, id, json(original)?, json(c)?)?;
        self.update_contact(id, &c)
    }

    fn rebased<T: DeserializeOwned>(
        &self,
        c: DavCollection,
        id: i64,
        original: Value,
        form: Value,
    ) -> Result<T> {
        let current = self.item_json(c, id)?;
        if current == original {
            return parse(form);
        }
        parse(rebase(item_kind(c), &original, &form, &current))
    }

    // ---------- Clashes to review ----------

    fn conflict_rows(&self) -> Result<Vec<Row>> {
        let mut st = self.conn.prepare(
            "SELECT id, kind, item_id, fields, other, kept_local, created_at
             FROM sync_conflicts ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get::<_, String>(1)?,
                r.get(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get(5)?,
                r.get::<_, String>(6)?,
            ))
        })?;
        rows.map(|r| {
            let (id, kind, item_id, fields, other, kept_local, created_at) = r?;
            Ok(Row {
                id,
                kind: kind_from_db(&kind)?,
                item_id,
                fields: parse_text(&fields)?,
                other: parse_text(&other)?,
                kept_local,
                created_at: parse_ts(created_at)?,
            })
        })
        .collect()
    }

    /// Clashes not reviewed yet, oldest first.
    pub fn sync_conflicts(&self) -> Result<Vec<SyncConflict>> {
        let mut out = Vec::new();
        for r in self.conflict_rows()? {
            let used = self.item_json(collection(r.kind), r.item_id)?;
            let title = if r.kind == ItemKind::Contact { "full_name" } else { "summary" };
            out.push(SyncConflict {
                id: r.id,
                kind: r.kind,
                item_id: r.item_id,
                title: used[title].as_str().unwrap_or_default().to_string(),
                fields: r
                    .fields
                    .into_iter()
                    .map(|name| ConflictField {
                        used: used[&name].clone(),
                        other: r.other[&name].clone(),
                        name,
                    })
                    .collect(),
                kept_local: r.kept_local,
                created_at: r.created_at,
            });
        }
        Ok(out)
    }

    /// Settles a clash: leaves the item as it is or puts in the other version, which is uploaded
    /// on the next sync.
    pub fn resolve_conflict(&self, id: i64, use_other: bool) -> Result<()> {
        let row = self.conflict_rows()?.into_iter().find(|r| r.id == id).ok_or(Error::NotFound)?;
        // Without a transaction: changing a task opens its own.
        if use_other {
            let c = collection(row.kind);
            let mut item = self.item_json(c, row.item_id)?;
            for f in &row.fields {
                item[f] = row.other[f].clone();
            }
            match row.kind {
                ItemKind::Event => self.update_event(row.item_id, &parse(item)?).map(|_| ())?,
                ItemKind::Task => self.update_task(row.item_id, &parse(item)?).map(|_| ())?,
                ItemKind::Contact => self.update_contact(row.item_id, &parse(item)?).map(|_| ())?,
            }
        }
        self.conn.execute("DELETE FROM sync_conflicts WHERE id = ?1", [id])?;
        Ok(())
    }
}
