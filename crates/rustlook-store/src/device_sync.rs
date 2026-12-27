// SPDX-License-Identifier: GPL-3.0-or-later
//! What is synced between the user's devices: finds what has changed here since the last time
//! and puts here what changed on the others. How two versions merge is in
//! [`rustlook_core::device_sync`]; where they are left, in the service.
//!
//! Ids are different on each device, so every item has a key and refers to others by theirs.
//! What cannot be placed yet (a rule for an account that is not on this device) waits in
//! `sync_records`.

use crate::{Error, Result, Store, spam};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Utc};
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use rustlook_core::device_sync::{Lost, Record};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

type Values = BTreeMap<String, Value>;
/// Records by kind and key.
pub type Records = BTreeMap<String, BTreeMap<String, Record>>;

pub const SETTINGS: &str = "settings";
pub const MAIL: &str = "mail";
pub const CALENDAR: &str = "calendar";
pub const CONTACTS: &str = "contacts";
/// Apart from the contacts, so as not to send them all again when one changes.
pub const PHOTOS: &str = "photos";
pub const NOTES: &str = "notes";
pub const NEWS: &str = "news";
pub const JUNK: &str = "junk";
pub const PARTS: [&str; 8] = [SETTINGS, MAIL, CALENDAR, CONTACTS, PHOTOS, NOTES, NEWS, JUNK];

const SETTING: &str = "setting";
/// Name of the only field of a setting.
const VALUE: &str = "value";
/// Name that stands for binary data, in base64.
const BINARY: &str = "base64";
/// Key of the calendar and the address book that every database is created with.
const DEFAULT_KEY: &str = "default";

enum Ref {
    Account,
    Folder,
    /// A contact, also of an address book that syncs with a server. It may not be here.
    Contact,
    /// An item of another synced kind.
    Item(&'static str),
}

enum Key {
    /// Values of these columns: they identify the item on every device.
    Natural(&'static [&'static str]),
    /// Made from these columns the first time, so that the same item typed on two devices is
    /// one; it no longer changes with them.
    First(&'static [&'static str]),
}

struct Table {
    name: &'static str,
    /// Rows that are synced.
    filter: &'static str,
    columns: &'static [&'static str],
    refs: &'static [(&'static str, Ref)],
    key: Key,
    /// Column that cannot be repeated.
    unique: Option<&'static str>,
    /// Column for new rows only, with its SQL: it is not synced.
    insert: Option<(&'static str, &'static str)>,
    /// The first row is the one that every database is created with.
    first_is_default: bool,
    /// Columns that only make sense from the same device: they all win or lose at once.
    together: &'static [&'static str],
    /// Tables and columns of what it holds: it is not deleted while there is something inside.
    holds: &'static [(&'static str, &'static str)],
    /// If this text changes on two devices at once, both are kept. With the column of the title.
    keep_both: Option<(&'static str, &'static str)>,
}

enum Source {
    /// Given by the caller: they are not in the database.
    Settings,
    Snooze,
    Spam,
    Table(&'static Table),
}

struct Kind {
    name: &'static str,
    part: &'static str,
    source: Source,
}

const TABLE: Table = Table {
    name: "",
    filter: "1",
    columns: &[],
    refs: &[],
    key: Key::Natural(&[]),
    unique: None,
    insert: None,
    first_is_default: false,
    together: &[],
    holds: &[],
    keep_both: None,
};

const fn table(name: &'static str, part: &'static str, t: &'static Table) -> Kind {
    Kind { name, part, source: Source::Table(t) }
}

/// A text with formatting.
const RICH: &[&str] = &["body", "html", "images"];

/// Kinds, with those that others refer to first.
///
/// Left out on purpose: passwords and keys; scheduled messages and the auto-reply, which would
/// be sent once per device, and the webhooks, for the same reason; and what already syncs with a
/// server.
const KINDS: &[Kind] = &[
    Kind { name: SETTING, part: SETTINGS, source: Source::Settings },
    table(
        "signature",
        MAIL,
        &Table {
            name: "signatures",
            columns: &["name", "body", "html", "images", "is_default", "position"],
            refs: &[("account_id", Ref::Account)],
            // Not by id: saving them writes all the rows again.
            key: Key::Natural(&["account_id", "name"]),
            together: RICH,
            ..TABLE
        },
    ),
    table(
        "alias",
        MAIL,
        &Table {
            name: "account_aliases",
            columns: &["email", "name", "position"],
            refs: &[("account_id", Ref::Account)],
            key: Key::Natural(&["account_id", "email"]),
            ..TABLE
        },
    ),
    table(
        "template",
        MAIL,
        &Table {
            name: "templates",
            columns: &["name", "subject", "body", "html", "images"],
            key: Key::First(&["name"]),
            unique: Some("name"),
            together: RICH,
            keep_both: Some(("body", "name")),
            ..TABLE
        },
    ),
    table(
        "text_block",
        MAIL,
        &Table {
            name: "text_blocks",
            columns: &["name", "body", "html", "images"],
            key: Key::First(&["name"]),
            unique: Some("name"),
            together: RICH,
            keep_both: Some(("body", "name")),
            ..TABLE
        },
    ),
    table(
        "label",
        MAIL,
        &Table {
            name: "labels",
            columns: &["name", "color", "keyword", "position"],
            key: Key::Natural(&["keyword"]),
            unique: Some("name"),
            ..TABLE
        },
    ),
    table(
        "rule",
        MAIL,
        &Table {
            name: "rules",
            columns: &["name", "field", "contains", "action", "enabled"],
            refs: &[
                ("account_id", Ref::Account),
                ("target_folder_id", Ref::Folder),
                ("label_id", Ref::Item("label")),
            ],
            key: Key::First(&[
                "name",
                "account_id",
                "field",
                "contains",
                "action",
                "target_folder_id",
                "label_id",
            ]),
            ..TABLE
        },
    ),
    table(
        "saved_search",
        MAIL,
        &Table {
            name: "saved_searches",
            columns: &[
                "name",
                "query",
                "unread_only",
                "flagged_only",
                "attachments_only",
                "newer_than_days",
                "include_trash",
                "position",
                "sender",
                "recipient",
                "date_from",
                "date_to",
                "min_size",
                "max_size",
            ],
            refs: &[("account_id", Ref::Account), ("label_id", Ref::Item("label"))],
            key: Key::First(&["name", "query", "account_id", "label_id"]),
            ..TABLE
        },
    ),
    Kind { name: "snooze", part: MAIL, source: Source::Snooze },
    table(
        "calendar",
        CALENDAR,
        &Table {
            name: "calendars",
            filter: "t.dav_account_id IS NULL AND t.account_id IS NULL",
            columns: &["name", "color", "has_events", "has_tasks"],
            key: Key::First(&["name"]),
            first_is_default: true,
            holds: &[("events", "calendar_id"), ("tasks", "calendar_id")],
            ..TABLE
        },
    ),
    table(
        "event",
        CALENDAR,
        &Table {
            name: "events",
            filter: "t.calendar_id IN (SELECT id FROM calendars
                     WHERE dav_account_id IS NULL AND account_id IS NULL)",
            columns: &[
                "uid",
                "summary",
                "description",
                "location",
                "start_at",
                "end_at",
                "all_day",
                "rrule",
                "reminder",
            ],
            refs: &[("calendar_id", Ref::Item("calendar"))],
            key: Key::First(&["uid"]),
            ..TABLE
        },
    ),
    table(
        "task",
        CALENDAR,
        &Table {
            name: "tasks",
            filter: "t.calendar_id IN (SELECT id FROM calendars
                     WHERE dav_account_id IS NULL AND account_id IS NULL)",
            columns: &[
                "uid",
                "summary",
                "description",
                "due_at",
                "all_day",
                "priority",
                "status",
                "percent",
                "completed_at",
                "parent_uid",
                "depends_on",
                "labels",
            ],
            refs: &[("calendar_id", Ref::Item("calendar"))],
            key: Key::First(&["uid"]),
            ..TABLE
        },
    ),
    table(
        "address_book",
        CONTACTS,
        &Table {
            name: "address_books",
            filter: "t.dav_account_id IS NULL AND t.account_id IS NULL",
            columns: &["name"],
            key: Key::First(&["name"]),
            first_is_default: true,
            holds: &[("contacts", "address_book_id")],
            ..TABLE
        },
    ),
    table(
        "contact",
        CONTACTS,
        &Table {
            name: "contacts",
            filter: "t.address_book_id IN (SELECT id FROM address_books
                     WHERE dav_account_id IS NULL AND account_id IS NULL)",
            columns: &[
                "uid",
                "full_name",
                "emails",
                "phones",
                "organization",
                "notes",
                "categories",
                "custom",
            ],
            refs: &[("address_book_id", Ref::Item("address_book"))],
            key: Key::First(&["uid"]),
            ..TABLE
        },
    ),
    table(
        "contact_photo",
        PHOTOS,
        &Table {
            name: "contact_photos",
            filter: "t.contact_id IN (SELECT c.id FROM contacts c
                     JOIN address_books b ON b.id = c.address_book_id
                     WHERE b.dav_account_id IS NULL AND b.account_id IS NULL)",
            columns: &["data"],
            refs: &[("contact_id", Ref::Item("contact"))],
            key: Key::Natural(&["contact_id"]),
            ..TABLE
        },
    ),
    table(
        "contact_group",
        CONTACTS,
        &Table { name: "contact_groups", columns: &["name"], key: Key::First(&["name"]), ..TABLE },
    ),
    table(
        "contact_group_member",
        CONTACTS,
        &Table {
            name: "contact_group_members",
            columns: &["name", "email"],
            refs: &[("group_id", Ref::Item("contact_group")), ("contact_id", Ref::Contact)],
            key: Key::Natural(&["group_id", "email"]),
            insert: Some((
                "position",
                "(SELECT COALESCE(MAX(position), -1) + 1 FROM contact_group_members)",
            )),
            ..TABLE
        },
    ),
    table(
        "note_group",
        NOTES,
        &Table {
            name: "note_groups",
            columns: &["name"],
            key: Key::First(&["name"]),
            unique: Some("name"),
            holds: &[("notes", "group_id")],
            ..TABLE
        },
    ),
    table(
        "note",
        NOTES,
        &Table {
            name: "notes",
            columns: &["title", "body", "color", "pinned", "created_at", "updated_at"],
            refs: &[("group_id", Ref::Item("note_group"))],
            key: Key::First(&["created_at", "title", "body"]),
            keep_both: Some(("body", "title")),
            ..TABLE
        },
    ),
    table(
        "feed",
        NEWS,
        &Table {
            name: "feeds",
            columns: &["url", "custom_title", "folder", "update_minutes", "paused"],
            key: Key::Natural(&["url"]),
            ..TABLE
        },
    ),
    // Last: it refers to calendars and feeds.
    table(
        "notification_rule",
        MAIL,
        &Table {
            name: "notification_rules",
            columns: &["position", "kind", "action", "sender", "priority", "enabled"],
            refs: &[
                ("account_id", Ref::Account),
                ("folder_id", Ref::Folder),
                ("calendar_id", Ref::Item("calendar")),
                ("feed_id", Ref::Item("feed")),
            ],
            key: Key::First(&[
                "kind",
                "action",
                "sender",
                "priority",
                "account_id",
                "folder_id",
                "calendar_id",
                "feed_id",
            ]),
            ..TABLE
        },
    ),
    Kind { name: "junk", part: JUNK, source: Source::Spam },
];

/// The labels that every new database has must not bring back those deleted on the others.
fn keep_initial(kind: &str) -> bool {
    kind != "label"
}

/// An item as it is on this device.
struct Local {
    id: Option<i64>,
    /// Only for those with a natural key.
    key: Option<String>,
    /// `None`: it refers to something that is not synced, so neither is it.
    values: Option<Values>,
}

struct Row {
    record: Record,
    shadow: Option<Values>,
    local_id: Option<i64>,
}

/// What [`Store::sync_apply`] did.
#[derive(Debug, Default)]
pub struct Applied {
    /// Items that changed here.
    pub changed: usize,
    /// Settings to be changed by the caller; `None` removes one. Then it must call
    /// [`Store::sync_settings_applied`].
    pub settings: BTreeMap<String, Option<Value>>,
}

/// A file with changes in the storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncFile {
    pub name: String,
    pub version: String,
    pub device: String,
    pub device_name: String,
    pub saved_at: DateTime<Utc>,
}

/// What this device last sent of a part.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncPart {
    pub hash: Option<String>,
    pub mark: Option<String>,
}

fn short_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().take(10).map(|b| format!("{b:02x}")).collect()
}

fn corrupt(e: serde_json::Error) -> Error {
    Error::Corrupt(e.to_string())
}

fn to_json(v: ValueRef) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Blob(b) => json!({ BINARY: STANDARD.encode(b) }),
        ValueRef::Integer(n) => n.into(),
        ValueRef::Real(n) => n.into(),
        ValueRef::Text(t) => String::from_utf8_lossy(t).into(),
    }
}

fn to_sql(v: &Value) -> Sql {
    match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => i64::from(*b).into(),
        Value::Number(n) => match n.as_i64() {
            Some(n) => n.into(),
            None => n.as_f64().map_or(Sql::Null, Sql::Real),
        },
        Value::String(s) => s.clone().into(),
        v => match v.get(BINARY).and_then(Value::as_str) {
            Some(data) => STANDARD.decode(data).map_or(Sql::Null, Sql::Blob),
            None => v.to_string().into(),
        },
    }
}

fn is_constraint(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation)
}

fn account_id(c: &Connection, email: &str) -> Result<Option<i64>> {
    Ok(c.query_row("SELECT id FROM accounts WHERE lower(email) = lower(?1)", [email], |r| r.get(0))
        .optional()?)
}

/// Another item as it travels; `None` if the other devices would not know it.
fn ref_to_value(c: &Connection, r: &Ref, id: i64) -> Result<Option<Value>> {
    let found: Option<Value> = match r {
        Ref::Account => c
            .query_row("SELECT lower(email) FROM accounts WHERE id = ?1", [id], |r| {
                Ok(Value::String(r.get(0)?))
            })
            .optional()?,
        Ref::Folder => c
            .query_row(
                "SELECT lower(a.email), f.path FROM folders f JOIN accounts a ON a.id = f.account_id
                 WHERE f.id = ?1",
                [id],
                |r| Ok(json!([r.get::<_, String>(0)?, r.get::<_, String>(1)?])),
            )
            .optional()?,
        // With the account it comes from, to tell a deleted contact from a removed account.
        Ref::Contact => c
            .prepare_cached(
                "SELECT c.uid, COALESCE(d.url || ' ' || d.username, lower(a.email))
                 FROM contacts c JOIN address_books b ON b.id = c.address_book_id
                 LEFT JOIN dav_accounts d ON d.id = b.dav_account_id
                 LEFT JOIN accounts a ON a.id = b.account_id WHERE c.id = ?1",
            )?
            .query_row([id], |r| {
                Ok(json!([r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?]))
            })
            .optional()?,
        Ref::Item(kind) => c
            .prepare_cached("SELECT key FROM sync_records WHERE kind = ?1 AND local_id = ?2")?
            .query_row(params![kind, id], |r| Ok(Value::String(r.get(0)?)))
            .optional()?,
    };
    Ok(found)
}

/// Id here of another item; `None` if it is not here.
fn value_to_ref(c: &Connection, r: &Ref, v: &Value) -> Result<Option<i64>> {
    match r {
        Ref::Account => account_id(c, v.as_str().unwrap_or_default()),
        Ref::Folder => {
            let part = |i: usize| v[i].as_str().unwrap_or_default();
            let Some(account) = account_id(c, part(0))? else { return Ok(None) };
            Ok(c.query_row(
                "SELECT id FROM folders WHERE account_id = ?1 AND path = ?2",
                params![account, part(1)],
                |r| r.get(0),
            )
            .optional()?)
        }
        Ref::Contact => Ok(c
            .prepare_cached("SELECT id FROM contacts WHERE uid = ?1 ORDER BY id LIMIT 1")?
            .query_row([v[0].as_str()], |r| r.get(0))
            .optional()?),
        Ref::Item(kind) => Ok(c
            .prepare_cached(
                "SELECT local_id FROM sync_records
                 WHERE kind = ?1 AND key = ?2 AND shadow IS NOT NULL",
            )?
            .query_row(params![kind, v.as_str()], |r| r.get(0))
            .optional()?
            .flatten()),
    }
}

impl Table {
    fn all_columns(&self) -> impl Iterator<Item = &'static str> {
        self.columns.iter().copied().chain(self.refs.iter().map(|(c, _)| *c))
    }

    fn read(&self, c: &Connection, only: Option<i64>) -> Result<Vec<Local>> {
        let columns: Vec<&str> = self.all_columns().collect();
        let mut st = c.prepare_cached(&format!(
            "SELECT t.rowid, {} FROM {} t WHERE ({}) AND (?1 IS NULL OR t.rowid = ?1) ORDER BY t.rowid",
            columns.iter().map(|c| format!("t.{c}")).collect::<Vec<_>>().join(", "),
            self.name,
            self.filter
        ))?;
        let mut rows = st.query([only])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let mut values = Some(Values::new());
            for (i, column) in columns.iter().enumerate() {
                let mut v = to_json(r.get_ref(i + 1)?);
                let reference = self.refs.iter().find(|(c, _)| c == column);
                if let (Some((_, reference)), Some(id)) = (reference, v.as_i64()) {
                    match ref_to_value(c, reference, id)? {
                        Some(found) => v = found,
                        None => values = None,
                    }
                }
                if let Some(values) = &mut values {
                    values.insert(column.to_string(), v);
                }
            }
            let key = match (&self.key, &values) {
                (Key::Natural(columns), Some(v)) => Some(joined(v, columns).to_lowercase()),
                _ => None,
            };
            out.push(Local { id: Some(id), key, values });
        }
        Ok(out)
    }

    /// Key for an item without one. `taken` says which cannot be used.
    fn new_key(&self, id: i64, values: &Values, taken: impl Fn(&str) -> bool) -> String {
        let columns = match &self.key {
            Key::Natural(c) | Key::First(c) => c,
        };
        let base = match (id, self.first_is_default) {
            (1, true) => DEFAULT_KEY.to_string(),
            _ => short_hash(&joined(values, columns).to_lowercase()),
        };
        if !taken(&base) {
            return base;
        }
        let mut keys = (2..).map(|n| format!("{base}#{n}"));
        keys.find(|k| !taken(k)).unwrap_or(base)
    }

    /// Writes the item and returns its id, or `None` if something it needs is not here.
    fn write(&self, c: &Connection, id: Option<i64>, values: &Values) -> Result<Option<i64>> {
        let mut columns = Vec::new();
        let mut args = Vec::new();
        for column in self.all_columns() {
            // Missing if it comes from an older version.
            let Some(v) = values.get(column) else { continue };
            let reference = self.refs.iter().find(|(c, _)| *c == column);
            args.push(match reference {
                Some((_, r)) if !v.is_null() => match value_to_ref(c, r, v)? {
                    Some(id) => id.into(),
                    // The address is enough.
                    None if matches!(r, Ref::Contact) => Sql::Null,
                    None => return Ok(None),
                },
                _ => to_sql(v),
            });
            columns.push(column);
        }
        if columns.is_empty() {
            return Ok(None);
        }
        let sql = match id {
            Some(_) => format!(
                "UPDATE {} SET {} WHERE rowid = ?{}",
                self.name,
                (1..)
                    .zip(&columns)
                    .map(|(i, c)| format!("{c} = ?{i}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                columns.len() + 1
            ),
            None => {
                let mut names = columns.clone();
                let mut values: Vec<_> = (1..=columns.len()).map(|i| format!("?{i}")).collect();
                if let Some((column, sql)) = self.insert {
                    names.push(column);
                    values.push(sql.into());
                }
                let (names, values) = (names.join(", "), values.join(", "));
                format!("INSERT INTO {} ({names}) VALUES ({values})", self.name)
            }
        };
        args.extend(id.map(Sql::from));
        let mut st = c.prepare_cached(&sql)?;
        // The name may be in use by something created here.
        let name = self.unique.and_then(|u| columns.iter().position(|c| *c == u));
        let original = name.map(|i| values[columns[i]].as_str().unwrap_or_default());
        for n in 2..20 {
            match st.execute(params_from_iter(&args)) {
                Ok(0) => return Ok(None),
                Ok(_) => return Ok(Some(id.unwrap_or_else(|| c.last_insert_rowid()))),
                Err(e) if is_constraint(&e) => {
                    let (Some(i), Some(original)) = (name, original) else { break };
                    args[i] = format!("{original} ({n})").into();
                }
                Err(e) => return Err(e.into()),
            }
        }
        // For example, a kind of rule that this version does not know: it waits.
        Ok(None)
    }

    /// Deletes the item. `false` if it still holds something.
    fn delete(&self, c: &Connection, id: i64) -> Result<bool> {
        for (table, column) in self.holds {
            let any: bool = c.query_row(
                &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE {column} = ?1)"),
                [id],
                |r| r.get(0),
            )?;
            if any {
                return Ok(false);
            }
        }
        c.execute(&format!("DELETE FROM {} WHERE rowid = ?1", self.name), [id])?;
        Ok(true)
    }

    /// Whether the account it belonged to has been removed from this device: then the item went
    /// with it, but it must not disappear from the others.
    fn lost_account(&self, c: &Connection, shadow: &Values) -> Result<bool> {
        for (column, r) in self.refs {
            if let (Ref::Contact, Some(from)) = (r, shadow.get(*column).and_then(|v| v[1].as_str()))
            {
                let here: bool = c.query_row(
                    "SELECT EXISTS (SELECT 1 FROM dav_accounts WHERE url || ' ' || username = ?1)
                     OR EXISTS (SELECT 1 FROM accounts WHERE lower(email) = ?1)",
                    [from],
                    |r| r.get(0),
                )?;
                if !here {
                    return Ok(true);
                }
            }
            let email = match (r, shadow.get(*column)) {
                (Ref::Account, Some(v)) => v.as_str(),
                (Ref::Folder, Some(v)) => v[0].as_str(),
                _ => None,
            };
            if let Some(email) = email
                && account_id(c, email)?.is_none()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn joined(values: &Values, columns: &[&str]) -> String {
    let text = |c: &&str| match values.get(*c) {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => String::new(),
    };
    columns.iter().map(text).collect::<Vec<_>>().join("\n")
}

fn split_key(key: &str) -> (&str, &str) {
    key.split_once('\n').unwrap_or((key, ""))
}

fn until(values: &Values) -> Option<DateTime<Utc>> {
    values.get("until")?.as_str()?.parse().ok()
}

/// Messages that can be snoozed: not the copy in Sent of one written to oneself.
const SNOOZABLE: &str = "folder_id IN (SELECT id FROM folders WHERE account_id = ?1
     AND (role IS NULL OR role = 'inbox')) AND message_id = ?2";

type ReadRow = fn(&rusqlite::Row) -> rusqlite::Result<(String, Vec<(&'static str, Value)>)>;

impl Source {
    fn read(&self, c: &Connection, settings: &Values) -> Result<Vec<Local>> {
        let natural =
            |key: String, values: Values| Local { id: None, key: Some(key), values: Some(values) };
        let value = |name: &str, v: Value| Values::from([(name.to_string(), v)]);
        let (sql, make): (&str, ReadRow) = match self {
            Source::Table(t) => return t.read(c, None),
            Source::Settings => {
                let one = |(k, v): (&String, &Value)| natural(k.clone(), value(VALUE, v.clone()));
                return Ok(settings.iter().map(one).collect());
            }
            Source::Snooze => (
                "SELECT lower(a.email) || char(10) || m.message_id, MAX(m.snoozed_until)
                     FROM messages m JOIN folders f ON f.id = m.folder_id
                     JOIN accounts a ON a.id = f.account_id
                     WHERE m.snoozed_until IS NOT NULL AND m.message_id IS NOT NULL GROUP BY 1",
                |r| Ok((r.get(0)?, vec![("until", to_json(r.get_ref(1)?))])),
            ),
            Source::Spam => ("SELECT message_key, is_spam, tokens FROM spam_trained", |r| {
                let spam: bool = r.get(1)?;
                Ok((r.get(0)?, vec![("is_spam", spam.into()), ("tokens", to_json(r.get_ref(2)?))]))
            }),
        };
        let mut st = c.prepare(sql)?;
        let rows = st.query_map([], make)?;
        rows.map(|r| {
            let (key, values) = r?;
            Ok(natural(key, values.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
        })
        .collect()
    }

    /// What to do with something that was here and no longer is.
    fn gone(&self, c: &Connection, key: &str, shadow: &Values, now: DateTime<Utc>) -> Result<Gone> {
        let detached = match self {
            Source::Table(t) => t.lost_account(c, shadow)?,
            Source::Snooze if until(shadow).is_none_or(|t| t <= now) => return Ok(Gone::Forget),
            Source::Snooze => {
                let (email, id) = split_key(key);
                match account_id(c, email)? {
                    None => true,
                    // It may be downloaded again.
                    Some(account) => !c.query_row(
                        &format!("SELECT EXISTS (SELECT 1 FROM messages WHERE {SNOOZABLE})"),
                        params![account, id],
                        |r| r.get::<_, bool>(0),
                    )?,
                }
            }
            Source::Settings | Source::Spam => false,
        };
        Ok(if detached { Gone::Detach } else { Gone::Delete })
    }

    /// Puts the item here and returns it as it was left, with its id, or `None` if it cannot be.
    fn write(
        &self,
        c: &Connection,
        key: &str,
        id: Option<i64>,
        values: &Values,
    ) -> Result<Option<(Option<i64>, Values)>> {
        let text = |name: &str| values.get(name).and_then(Value::as_str);
        let here = match self {
            Source::Settings => false,
            Source::Table(t) => {
                let Some(id) = t.write(c, id, values)? else { return Ok(None) };
                let here = t.read(c, Some(id))?.pop();
                return Ok(here.and_then(|l| Some((l.id, l.values?))));
            }
            Source::Snooze => {
                let (email, message) = split_key(key);
                let Some(account) = account_id(c, email)? else { return Ok(None) };
                let sql = format!("UPDATE messages SET snoozed_until = ?3 WHERE {SNOOZABLE}");
                c.execute(&sql, params![account, message, text("until")])? > 0
            }
            Source::Spam => {
                let words: Vec<String> =
                    text("tokens").unwrap_or_default().lines().map(str::to_string).collect();
                let is_spam = values.get("is_spam").and_then(Value::as_bool).unwrap_or_default();
                spam::train(c, key, &words, is_spam)?;
                true
            }
        };
        Ok(here.then(|| (None, values.clone())))
    }

    /// Deletes the item here. `false` if it must stay.
    fn delete(&self, c: &Connection, key: &str, id: Option<i64>) -> Result<bool> {
        match self {
            Source::Table(t) => return id.map_or(Ok(true), |id| t.delete(c, id)),
            Source::Settings => {}
            Source::Snooze => {
                let (email, message) = split_key(key);
                if let Some(account) = account_id(c, email)? {
                    let sql = format!("UPDATE messages SET snoozed_until = NULL WHERE {SNOOZABLE}");
                    c.execute(&sql, params![account, message])?;
                }
            }
            Source::Spam => {
                spam::forget(c, key)?;
            }
        }
        Ok(true)
    }
}

enum Gone {
    /// Deleted here: also on the others.
    Delete,
    /// It is not here, but it still is on the others.
    Detach,
    /// It is no longer of use anywhere.
    Forget,
}

fn load(c: &Connection, kind: &str) -> Result<BTreeMap<String, Row>> {
    let mut st =
        c.prepare_cached("SELECT key, record, shadow, local_id FROM sync_records WHERE kind = ?1")?;
    let mut rows = st.query([kind])?;
    let mut out = BTreeMap::new();
    while let Some(r) = rows.next()? {
        let shadow: Option<String> = r.get(2)?;
        let row = Row {
            record: serde_json::from_str(r.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?)
                .map_err(corrupt)?,
            shadow: shadow.map(|s| serde_json::from_str(&s)).transpose().map_err(corrupt)?,
            local_id: r.get(3)?,
        };
        out.insert(r.get(0)?, row);
    }
    Ok(out)
}

fn store_row(c: &Connection, part: &str, kind: &str, key: &str, row: &Row) -> Result<()> {
    let json = |v: &Values| serde_json::to_string(v).map_err(corrupt);
    c.prepare_cached(
        "INSERT OR REPLACE INTO sync_records (part, kind, key, record, shadow, local_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute(params![
        part,
        kind,
        key,
        serde_json::to_string(&row.record).map_err(corrupt)?,
        row.shadow.as_ref().map(json).transpose()?,
        row.local_id,
    ])?;
    Ok(())
}

fn forget_row(c: &Connection, kind: &str, key: &str) -> Result<()> {
    c.execute("DELETE FROM sync_records WHERE kind = ?1 AND key = ?2", [kind, key])?;
    Ok(())
}

/// The version that lost, as another item, if the kind keeps both. Its key and its times come
/// from the change itself, so every device creates the same one.
fn other_version(t: &Table, key: &str, merged: &Record, lost: &[Lost]) -> Option<(String, Record)> {
    let (text, title) = t.keep_both?;
    let change = &lost.iter().find(|l| l.field == text)?.change;
    let mut copy = Record::default();
    let mut values = merged.values();
    values.extend(lost.iter().map(|l| (l.field.clone(), l.change.value.clone())));
    let name = values.get(title).and_then(Value::as_str).unwrap_or_default();
    values.insert(title.into(), format!("{name} (2)").into());
    copy.change(&change.device, change.time, false, values);
    Some((short_hash(&format!("{key}\n{}", change.value)), copy))
}

impl Store {
    fn sync_kinds(parts: &[&str]) -> impl DoubleEndedIterator<Item = &'static Kind> {
        KINDS.iter().filter(move |k| parts.contains(&k.part))
    }

    /// Notes down what has changed here since the last time, in the parts already shared or
    /// that `start` starts to share: `true` if other devices share it already, so what they have
    /// goes first. `settings` are the current ones and `defaults`, the initial ones.
    pub fn sync_capture(
        &mut self,
        device: &str,
        now: DateTime<Utc>,
        parts: &[&str],
        start: impl Fn(&str) -> Option<bool>,
        settings: &Values,
        defaults: &Values,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let ms = now.timestamp_millis();
        let mut ready = Vec::new();
        let mut joining = HashSet::new();
        for part in parts {
            let known: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM sync_parts WHERE part = ?1)",
                [part],
                |r| r.get(0),
            )?;
            if !known {
                let Some(others) = start(part) else { continue };
                tx.execute("INSERT INTO sync_parts (part) VALUES (?1)", [part])?;
                if others {
                    joining.insert(*part);
                }
            }
            ready.push(*part);
        }
        for kind in Self::sync_kinds(&ready) {
            let mut rows = load(&tx, kind.name)?;
            let by_id: HashMap<i64, String> =
                rows.iter().filter_map(|(k, r)| Some((r.local_id?, k.clone()))).collect();
            let mut here = HashSet::new();
            for local in kind.source.read(&tx, settings)? {
                let key = match (local.key, local.id) {
                    (Some(key), _) => key,
                    (None, Some(id)) => match (by_id.get(&id), &local.values, &kind.source) {
                        (Some(key), ..) => key.clone(),
                        (None, Some(v), Source::Table(t)) => {
                            // One waiting for its place is the same item, now created here too.
                            t.new_key(id, v, |k| rows.get(k).is_some_and(|r| r.shadow.is_some()))
                        }
                        _ => continue,
                    },
                    _ => continue,
                };
                here.insert(key.clone());
                let Some(values) = local.values else { continue };
                let row = rows.entry(key.clone()).or_insert_with(|| Row {
                    record: Record::default(),
                    shadow: None,
                    local_id: None,
                });
                let same = row.shadow.as_ref() == Some(&values) && row.local_id == local.id;
                if same {
                    continue;
                }
                let is_default = kind.name == SETTING && defaults.get(&key) == values.get(VALUE);
                let initial = joining.contains(kind.part) || is_default;
                let missing = |row: &Row| -> Values {
                    let known = &row.record.fields;
                    let new = values.iter().filter(|(k, _)| !known.contains_key(*k));
                    new.map(|(k, v)| (k.clone(), v.clone())).collect()
                };
                match &row.shadow {
                    _ if row.record.is_deleted() => {
                        // A setting can go back to its default value on purpose.
                        let first = row.record.deleted.is_none();
                        row.record.change(device, ms, initial && first, values.clone());
                        row.shadow = Some(values);
                    }
                    // It was waiting: what the others have goes first.
                    None => {
                        let new = missing(row);
                        row.record.change(device, ms, true, new);
                    }
                    Some(shadow) => {
                        let differs =
                            |k: &str| shadow.get(k).is_some_and(|old| Some(old) != values.get(k));
                        let together = match &kind.source {
                            Source::Table(t) if t.together.iter().any(|k| differs(k)) => t.together,
                            _ => &[],
                        };
                        let changed = values
                            .iter()
                            .filter(|(k, _)| differs(k) || together.contains(&k.as_str()))
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect::<Vec<_>>();
                        // Columns that did not exist until this version.
                        let new = missing(row);
                        row.record.change(device, ms, true, new);
                        if !changed.is_empty() {
                            row.record.change(device, ms, false, changed);
                        }
                        row.shadow = Some(values);
                    }
                }
                row.local_id = local.id;
                store_row(&tx, kind.part, kind.name, &key, row)?;
            }
            for (key, row) in &mut rows {
                let Some(shadow) = row.shadow.as_ref().filter(|_| !here.contains(key)) else {
                    continue;
                };
                match kind.source.gone(&tx, key, shadow, now)? {
                    Gone::Forget => {
                        forget_row(&tx, kind.name, key)?;
                        continue;
                    }
                    Gone::Delete if !row.record.is_deleted() => row.record.delete(device, ms),
                    Gone::Delete | Gone::Detach => {}
                }
                row.shadow = None;
                row.local_id = None;
                store_row(&tx, kind.part, kind.name, key, row)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Joins what another device knows of a part. Kinds of newer versions are kept, to pass
    /// them on.
    pub fn sync_merge(&mut self, part: &str, theirs: &Records, now: DateTime<Utc>) -> Result<()> {
        let tx = self.conn.transaction()?;
        let ms = now.timestamp_millis();
        for (kind, records) in theirs {
            let table = KINDS.iter().find(|k| k.name == kind).and_then(|k| match &k.source {
                Source::Table(t) => Some(t),
                _ => None,
            });
            let mut rows = load(&tx, kind)?;
            for (key, theirs) in records {
                let over = kind == "snooze"
                    && !theirs.is_deleted()
                    && until(&theirs.values()).is_none_or(|t| t <= now);
                if over || (theirs.expired(ms) && !rows.contains_key(key)) {
                    continue;
                }
                let row = rows.entry(key.clone()).or_insert_with(|| Row {
                    record: Record::default(),
                    shadow: None,
                    local_id: None,
                });
                let before = row.record.clone();
                let lost = row.record.merge(theirs, keep_initial(kind));
                if row.record == before {
                    continue;
                }
                store_row(&tx, part, kind, key, row)?;
                let copy = table.and_then(|t| other_version(t, key, &row.record, &lost));
                if let Some((key, copy)) = copy {
                    let mut row = load(&tx, kind)?.remove(&key).unwrap_or(Row {
                        record: Record::default(),
                        shadow: None,
                        local_id: None,
                    });
                    // If it was deleted later, it does not come back.
                    row.record.merge(&copy, false);
                    store_row(&tx, part, kind, &key, &row)?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Puts here what the others have changed. It must follow [`sync_capture`](Self::sync_capture)
    /// without letting go of the store, or changes made in between would be lost.
    pub fn sync_apply(
        &mut self,
        device: &str,
        now: DateTime<Utc>,
        parts: &[&str],
    ) -> Result<Applied> {
        let tx = self.conn.transaction()?;
        let mut out = Applied::default();
        let ms = now.timestamp_millis();
        // Twice: a name may be free only after deleting, and what was deleted may have to stay.
        for _ in 0..2 {
            for kind in Self::sync_kinds(parts) {
                for (key, mut row) in load(&tx, kind.name)? {
                    let values = row.record.values();
                    let differs = values
                        .iter()
                        .any(|(k, v)| row.shadow.as_ref().and_then(|s| s.get(k)) != Some(v));
                    if row.record.is_deleted() || !differs {
                        continue;
                    }
                    if let Source::Settings = kind.source {
                        out.settings.insert(key, values.get(VALUE).cloned());
                        continue;
                    }
                    let Some((id, here)) = kind.source.write(&tx, &key, row.local_id, &values)?
                    else {
                        continue;
                    };
                    if row.shadow.as_ref() != Some(&here) || row.local_id != id {
                        out.changed += 1;
                        row.shadow = Some(here);
                        row.local_id = id;
                        store_row(&tx, kind.part, kind.name, &key, &row)?;
                    }
                }
            }
            for kind in Self::sync_kinds(parts).rev() {
                for (key, mut row) in load(&tx, kind.name)? {
                    if !row.record.is_deleted() {
                        continue;
                    }
                    let Some(shadow) = row.shadow.take() else {
                        if row.record.expired(ms) {
                            forget_row(&tx, kind.name, &key)?;
                        }
                        continue;
                    };
                    if let Source::Settings = kind.source {
                        out.settings.insert(key, None);
                        continue;
                    }
                    if kind.source.delete(&tx, &key, row.local_id)? {
                        row.local_id = None;
                        out.changed += 1;
                    } else {
                        // Something was put inside on this device: it comes back everywhere.
                        row.record.change(device, ms, false, shadow.clone());
                        row.shadow = Some(shadow);
                    }
                    store_row(&tx, kind.part, kind.name, &key, &row)?;
                }
            }
        }
        // Two devices may have chosen different ones at once. It is noted down as a change made
        // here; the others choose the same one.
        out.changed += tx.execute(
            "UPDATE signatures SET is_default = 0 WHERE is_default AND EXISTS (
                 SELECT 1 FROM signatures o WHERE o.account_id = signatures.account_id
                 AND o.is_default AND o.name < signatures.name)",
            [],
        )?;
        tx.commit()?;
        Ok(out)
    }

    /// Notes down how the settings of [`Applied::settings`] were left. Returns how many changed.
    pub fn sync_settings_applied(
        &mut self,
        asked: &BTreeMap<String, Option<Value>>,
        settings: &Values,
    ) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut rows = load(&tx, SETTING)?;
        let mut changed = 0;
        for key in asked.keys() {
            let Some(row) = rows.get_mut(key) else { continue };
            let here = settings.get(key).map(|v| Values::from([(VALUE.to_string(), v.clone())]));
            if row.shadow != here {
                changed += 1;
                row.shadow = here;
                store_row(&tx, SETTINGS, SETTING, key, row)?;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Everything known of a part, to send it.
    pub fn sync_records(&self, part: &str) -> Result<Records> {
        let mut st = self.conn.prepare(
            "SELECT kind, key, record FROM sync_records WHERE part = ?1 ORDER BY kind, key",
        )?;
        let mut rows = st.query([part])?;
        let mut out = Records::new();
        while let Some(r) = rows.next()? {
            let record =
                serde_json::from_str(r.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?)
                    .map_err(corrupt)?;
            out.entry(r.get(0)?).or_default().insert(r.get(1)?, record);
        }
        Ok(out)
    }

    // ---- What was sent and read ----

    /// Id of this device, and when it last synced.
    pub fn sync_device(&self) -> Result<Option<(String, Option<DateTime<Utc>>)>> {
        let row: Option<(String, Option<String>)> = self
            .conn
            .query_row("SELECT device, last_sync FROM sync_device", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        Ok(row.map(|(id, at)| (id, at.and_then(|t| t.parse().ok()))))
    }

    /// New id for this device. Everything is sent again under it.
    pub fn set_sync_device(&self, device: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sync_device (id, device) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET device = excluded.device",
            [device],
        )?;
        self.conn.execute("UPDATE sync_parts SET hash = NULL, mark = NULL", [])?;
        Ok(())
    }

    pub fn set_last_device_sync(&self, at: DateTime<Utc>) -> Result<()> {
        self.conn.execute("UPDATE sync_device SET last_sync = ?1", [at.to_rfc3339()])?;
        Ok(())
    }

    pub fn sync_part(&self, part: &str) -> Result<SyncPart> {
        let row = self
            .conn
            .query_row("SELECT hash, mark FROM sync_parts WHERE part = ?1", [part], |r| {
                Ok(SyncPart { hash: r.get(0)?, mark: r.get(1)? })
            })
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    pub fn set_sync_part(&self, part: &str, sent: &SyncPart) -> Result<()> {
        self.conn.execute(
            "UPDATE sync_parts SET hash = ?2, mark = ?3 WHERE part = ?1",
            params![part, sent.hash, sent.mark],
        )?;
        Ok(())
    }

    pub fn sync_files(&self) -> Result<Vec<SyncFile>> {
        let mut st = self.conn.prepare(
            "SELECT name, version, device, device_name, saved_at FROM sync_files ORDER BY name",
        )?;
        let rows = st.query_map([], |r| {
            let at: String = r.get(4)?;
            Ok(SyncFile {
                name: r.get(0)?,
                version: r.get(1)?,
                device: r.get(2)?,
                device_name: r.get(3)?,
                saved_at: at.parse().unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_sync_file(&self, f: &SyncFile) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO sync_files (name, version, device, device_name, saved_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![f.name, f.version, f.device, f.device_name, f.saved_at.to_rfc3339()],
        )?;
        Ok(())
    }

    /// Forgets the files that are no longer in the storage.
    pub fn keep_sync_files(&self, names: &[&str]) -> Result<()> {
        for f in self.sync_files()?.iter().filter(|f| !names.contains(&f.name.as_str())) {
            self.conn.execute("DELETE FROM sync_files WHERE name = ?1", [&f.name])?;
        }
        Ok(())
    }

    /// Forgets everything about the sync, but none of the items.
    pub fn sync_reset(&self) -> Result<()> {
        self.conn.execute_batch(
            "DELETE FROM sync_records; DELETE FROM sync_parts; DELETE FROM sync_files;
             DELETE FROM sync_device;",
        )?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "device_sync_tests.rs"]
mod tests;
