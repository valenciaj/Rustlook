// SPDX-License-Identifier: GPL-3.0-or-later
//! Backups: a copy of the whole database encrypted with a password, in a single file.
//!
//! The database's own key is random and lives in the keyring of this computer, so a plain copy of
//! the file would be useless anywhere else. A backup is another SQLCipher database whose key comes
//! from the password. Two extra tables hold what is not in the database: the settings and the
//! secrets of the keyring.

use crate::{Error, MIGRATIONS, Result, Store};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use rustlook_i18n::tr;
use std::path::{Path, PathBuf};

/// A secret of the keyring, as it is stored in a backup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupSecret {
    pub kind: String,
    /// Account or key it belongs to; 0 if there is only one of its kind.
    pub id: i64,
    pub label: String,
    pub value: String,
}

/// What a backup holds besides the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupExtras {
    pub created_at: DateTime<Utc>,
    pub app_version: String,
    /// Contents of `config.toml`.
    pub config: String,
    pub secrets: Vec<BackupSecret>,
}

/// What is shown of a backup before restoring it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupSummary {
    pub created_at: DateTime<Utc>,
    pub app_version: String,
    pub accounts: Vec<String>,
    pub messages: i64,
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| Error::Invalid(tr("the path of the file is not valid").into()))
}

/// Address to read a file as it is: without locks (network drives may not have them), without
/// creating it and without leaving anything next to it.
fn read_only_uri(path: &Path) -> Result<String> {
    let path = utf8(path)?;
    let path = if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() };
    let root = if path.starts_with('/') { "" } else { "/" };
    let mut uri = format!("file://{root}");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(uri + "?immutable=1")
}

/// Copies the database of `conn` into the new file `target`, encrypted with `password`.
fn export(conn: &Connection, target: &Path, password: &str, extras: &BackupExtras) -> Result<()> {
    // With an empty key SQLCipher would not encrypt anything.
    if password.is_empty() {
        return Err(Error::Invalid(tr("a password is needed").into()));
    }
    conn.execute("ATTACH DATABASE ?1 AS backup KEY ?2", [utf8(target)?, password])?;
    let result: Result<()> = (|| {
        // In a transaction, so that everything is from the same moment.
        let tx = conn.unchecked_transaction()?;
        tx.query_row("SELECT sqlcipher_export('backup')", [], |_| Ok(()))?;
        let version: i64 = tx.query_row("PRAGMA main.user_version", [], |r| r.get(0))?;
        tx.execute_batch(&format!("PRAGMA backup.user_version = {version}"))?;
        write_extras(&tx, "backup", extras)?;
        tx.commit()?;
        Ok(())
    })();
    let detached = conn.execute_batch("DETACH DATABASE backup");
    result?;
    Ok(detached?)
}

fn write_extras(conn: &Connection, schema: &str, e: &BackupExtras) -> Result<()> {
    conn.execute_batch(&format!(
        "DROP TABLE IF EXISTS {schema}.backup_info;
         DROP TABLE IF EXISTS {schema}.backup_secrets;
         CREATE TABLE {schema}.backup_info (
             created_at TEXT NOT NULL, app_version TEXT NOT NULL, config TEXT NOT NULL);
         CREATE TABLE {schema}.backup_secrets (
             kind TEXT NOT NULL, id INTEGER NOT NULL, label TEXT NOT NULL, value TEXT NOT NULL,
             PRIMARY KEY (kind, id));"
    ))?;
    conn.execute(
        &format!("INSERT INTO {schema}.backup_info VALUES (?1, ?2, ?3)"),
        params![e.created_at.to_rfc3339_opts(SecondsFormat::Secs, true), e.app_version, e.config],
    )?;
    for s in &e.secrets {
        conn.execute(
            &format!("INSERT INTO {schema}.backup_secrets VALUES (?1, ?2, ?3, ?4)"),
            params![s.kind, s.id, s.label, s.value],
        )?;
    }
    Ok(())
}

/// Attaches the backup `file` to `conn` as `backup` and checks that it can be restored.
fn attach(conn: &Connection, file: &Path, password: &str) -> Result<BackupSummary> {
    if password.is_empty() {
        return Err(Error::BadKey);
    }
    conn.execute("ATTACH DATABASE ?1 AS backup KEY ?2", [&read_only_uri(file)?, password])
        .map_err(bad_key)?;
    let is_backup: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM backup.sqlite_master WHERE name = 'backup_info')",
            [],
            |r| r.get(0),
        )
        .map_err(bad_key)?;
    if !is_backup {
        return Err(Error::Invalid(tr("the file is not a Rustlook backup").into()));
    }
    let version: i64 = conn.query_row("PRAGMA backup.user_version", [], |r| r.get(0))?;
    if version > MIGRATIONS.len() as i64 {
        return Err(Error::Invalid(
            tr("the backup was made with a newer version of Rustlook; update Rustlook first")
                .into(),
        ));
    }
    let (created, app_version): (String, String) =
        conn.query_row("SELECT created_at, app_version FROM backup.backup_info", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let mut st = conn.prepare("SELECT email FROM backup.accounts ORDER BY id")?;
    let accounts = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let messages = conn.query_row("SELECT count(*) FROM backup.messages", [], |r| r.get(0))?;
    Ok(BackupSummary { created_at: parse_date(created)?, app_version, accounts, messages })
}

fn parse_date(s: String) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&s).map(|d| d.to_utc()).map_err(|_| Error::Corrupt(s))
}

/// What SQLite answers when the password is not the right one.
fn bad_key(e: rusqlite::Error) -> Error {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::NotADatabase) => Error::BadKey,
        _ => e.into(),
    }
}

/// Opens the backup `file` to see what is in it.
pub fn read_backup(file: &Path, password: &str) -> Result<BackupSummary> {
    attach(&Connection::open_in_memory()?, file, password)
}

/// Copies the backup `file` into the new database `target`, encrypted with the key `key`. The
/// settings and secrets are still inside: [`Store::backup_extras`] reads them.
pub fn unpack_backup(file: &Path, password: &str, target: &Path, key: &str) -> Result<()> {
    let conn = Connection::open(target)?;
    conn.pragma_update(None, "key", key)?;
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    attach(&conn, file, password)?;
    let tx = conn.unchecked_transaction()?;
    // Fails if any page with data is damaged: each one carries its own check.
    tx.query_row("SELECT sqlcipher_export('main', 'backup')", [], |_| Ok(()))?;
    let version: i64 = tx.query_row("PRAGMA backup.user_version", [], |r| r.get(0))?;
    tx.execute_batch(&format!("PRAGMA main.user_version = {version}"))?;
    tx.commit()?;
    Ok(())
}

/// Copies the database file `db`, whose key is `key`, into the backup `target`. It uses its own
/// connection: meanwhile, Rustlook can go on reading and writing.
pub fn back_up_file(
    db: &Path,
    key: &str,
    target: &Path,
    password: &str,
    extras: &BackupExtras,
) -> Result<()> {
    if !db.is_file() {
        return Err(Error::NotFound);
    }
    let conn = Connection::open(db)?;
    conn.pragma_update(None, "key", key)?;
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
        .map_err(bad_key)?;
    export(&conn, target, password, extras)
}

impl Store {
    /// File of the database. `None` if it is in memory.
    pub fn file(&self) -> Option<PathBuf> {
        self.conn.path().filter(|p| !p.is_empty()).map(PathBuf::from)
    }

    /// Backup from this connection, for databases that are not in a file.
    pub fn back_up(&self, target: &Path, password: &str, extras: &BackupExtras) -> Result<()> {
        self.conn.pragma_update(None, "foreign_keys", "OFF")?;
        let result = export(&self.conn, target, password, extras);
        self.conn.pragma_update(None, "foreign_keys", "ON")?;
        result
    }

    /// Settings and secrets saved in this database by a backup.
    pub fn backup_extras(&self) -> Result<Option<BackupExtras>> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'backup_info')",
            [],
            |r| r.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        let row: Option<(String, String, String)> = self
            .conn
            .query_row("SELECT created_at, app_version, config FROM backup_info", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let Some((created, app_version, config)) = row else { return Ok(None) };
        let mut st =
            self.conn.prepare("SELECT kind, id, label, value FROM backup_secrets ORDER BY 1, 2")?;
        let secrets = st
            .query_map([], |r| {
                Ok(BackupSecret {
                    kind: r.get(0)?,
                    id: r.get(1)?,
                    label: r.get(2)?,
                    value: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(BackupExtras { created_at: parse_date(created)?, app_version, config, secrets }))
    }

    /// Saves settings and secrets in this database, or removes them.
    pub fn set_backup_extras(&self, extras: Option<&BackupExtras>) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        match extras {
            Some(e) => write_extras(&tx, "main", e)?,
            None => tx.execute_batch(
                "DROP TABLE IF EXISTS backup_info; DROP TABLE IF EXISTS backup_secrets;",
            )?,
        }
        tx.commit()?;
        Ok(())
    }

    /// In a database that has just been restored, stops what would send mail on its own: the
    /// scheduled messages whose time has passed may have been sent after the backup, and
    /// `auto_replies` would answer everything received since then.
    pub fn stop_old_sends(&self, now: DateTime<Utc>, auto_replies: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE scheduled_messages SET status = 'failed', last_error = ?1
             WHERE status != 'failed' AND send_at <= ?2",
            [
                tr("a backup was restored; check Sent before retrying"),
                &now.to_rfc3339_opts(SecondsFormat::Secs, true),
            ],
        )?;
        // They were sent, or too long ago to matter.
        self.conn.execute("DELETE FROM webhook_deliveries", [])?;
        if auto_replies {
            self.conn.execute("UPDATE autoreplies SET enabled = 0", [])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoteFilter;
    use rustlook_core::{GroupMember, NewContact, NewContactGroup, NewNote, NewNoteGroup};

    fn extras() -> BackupExtras {
        BackupExtras {
            created_at: "2026-12-26T10:00:00Z".parse().unwrap(),
            app_version: "0.4.0".into(),
            config: "[mail]\npage_size = 300\n".into(),
            secrets: vec![BackupSecret {
                kind: "account-password".into(),
                id: 1,
                label: "Rustlook: ana@example.com".into(),
                value: "s3cr3t'\"".into(),
            }],
        }
    }

    fn fill(s: &mut Store) {
        let a = s.create_account(&crate::tests::new_account()).unwrap();
        let f = s.upsert_folder(a.id, "INBOX", "INBOX", None).unwrap();
        s.upsert_message(f, &crate::tests::msg(1, "Presupuesto", "Hola canción", 1)).unwrap();
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        // Characters that mean something in an address. Windows does not allow `?` in names.
        let odd = if cfg!(windows) { "100%25 ñ#" } else { "100%25 ñ?#" };
        let file = dir.path().join(format!("copia {odd}.rustlook-backup"));
        let (db, new) = (dir.path().join("a.db"), dir.path().join("b.db"));
        let mut original = Store::open(&db, "clave").unwrap();
        fill(&mut original);
        let group = original.add_note_group(&NewNoteGroup { name: "Casa".into() }).unwrap();
        let note = NewNote {
            title: "Compra".into(),
            body: "pan y café".into(),
            color: "#fff1a1".into(),
            group_id: Some(group.id),
            pinned: true,
        };
        original.add_note(&note).unwrap();
        let contact = NewContact {
            address_book_id: original.address_books().unwrap()[0].id,
            full_name: "Luis".into(),
            emails: vec!["luis@example.com".into()],
            categories: vec!["Amigos".into()],
            ..Default::default()
        };
        let contact = original.add_contact(&contact).unwrap();
        original.set_contact_photo(contact.id, Some(b"GIF89a")).unwrap();
        let member = GroupMember { contact_id: Some(contact.id), ..Default::default() };
        let members = NewContactGroup { name: "Equipo".into(), members: vec![member] };
        original.add_contact_group(&members).unwrap();
        back_up_file(&db, "clave", &file, "contraseña ' larga", &extras()).unwrap();

        let bytes = std::fs::read(&file).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3"));
        assert!(!bytes.windows(6).any(|w| w == b"s3cr3t"));
        assert!(matches!(read_backup(&file, "otra"), Err(Error::BadKey)));
        assert!(matches!(read_backup(&file, ""), Err(Error::BadKey)));
        let s = read_backup(&file, "contraseña ' larga").unwrap();
        assert_eq!((s.accounts, s.messages), (vec!["ana@example.com".to_string()], 1));

        unpack_backup(&file, "contraseña ' larga", &new, "otra clave").unwrap();
        let restored = Store::open(&new, "otra clave").unwrap();
        assert_eq!(restored.schema_version().unwrap(), original.schema_version().unwrap());
        assert_eq!(restored.backup_extras().unwrap(), Some(extras()));
        restored.set_backup_extras(None).unwrap();
        assert_eq!(restored.backup_extras().unwrap(), None);
        // Notes, groups and pictures come back.
        let notes = |s: &Store, query: &str| {
            let f = NoteFilter { query: query.into(), ..Default::default() };
            s.notes(&f, Default::default()).unwrap()
        };
        assert_eq!(notes(&restored, "cafe"), notes(&original, ""));
        assert_eq!(restored.note_groups().unwrap(), [group]);
        assert_eq!(restored.contact_groups().unwrap(), original.contact_groups().unwrap());
        assert_eq!(restored.contact(contact.id).unwrap(), contact);
        assert_eq!(restored.contact_photo(contact.id).unwrap().as_deref(), Some(&b"GIF89a"[..]));
        // Search and its triggers still work.
        assert_eq!(restored.search("cancion", None, 10).unwrap().len(), 1);
        let id = restored.search("cancion", None, 10).unwrap()[0].id;
        restored.delete_message(id).unwrap();
        assert!(restored.search("cancion", None, 10).unwrap().is_empty());
        let schema = |s: &Store| {
            let mut st =
                s.conn.prepare("SELECT type, name, sql FROM sqlite_master ORDER BY 1, 2").unwrap();
            let rows = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<String>>(2)?)))
                .unwrap();
            rows.collect::<rusqlite::Result<Vec<(String, String, Option<String>)>>>().unwrap()
        };
        assert_eq!(schema(&restored), schema(&original));
        // The original is left as it was.
        assert_eq!(original.backup_extras().unwrap(), None);
    }

    #[test]
    fn files_that_are_not_restored() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x");
        assert!(read_backup(&file, "pw").is_err());
        assert!(!file.exists());
        std::fs::write(&file, vec![7; 8192]).unwrap();
        assert!(matches!(read_backup(&file, "pw"), Err(Error::BadKey)));

        // Rustlook's own database is not a backup, even with its key.
        let db = dir.path().join("a.db");
        drop(Store::open(&db, "clave").unwrap());
        assert!(matches!(read_backup(&db, "clave"), Err(Error::Invalid(_))));

        // One from a newer version.
        let mut s = Store::open_in_memory().unwrap();
        fill(&mut s);
        s.conn.pragma_update(None, "user_version", 9999).unwrap();
        let newer = dir.path().join("newer");
        s.back_up(&newer, "pw", &extras()).unwrap();
        assert!(matches!(read_backup(&newer, "pw"), Err(Error::Invalid(_))));
        assert!(s.back_up(&dir.path().join("y"), "", &extras()).is_err());

        // A damaged one: it is noticed before replacing anything.
        s.conn.pragma_update(None, "user_version", MIGRATIONS.len() as i64).unwrap();
        let damaged = dir.path().join("damaged");
        s.back_up(&damaged, "pw", &extras()).unwrap();
        let mut bytes = std::fs::read(&damaged).unwrap();
        // In every page after the first one: those of the indexes are not read, but built again.
        for page in bytes.chunks_mut(4096).skip(1) {
            page[2000] ^= 1;
        }
        std::fs::write(&damaged, bytes).unwrap();
        assert!(unpack_backup(&damaged, "pw", &dir.path().join("z"), "k").is_err());
    }
}
