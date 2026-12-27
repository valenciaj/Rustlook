// SPDX-License-Identifier: GPL-3.0-or-later
//! Encrypted local storage (SQLCipher) with FTS5 search.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};
use rustlook_core::{
    Account, Address, Attachment, AuthMethod, AutoReply, Flags, Folder, FolderRole, MessageBody,
    MessageSummary, NewAccount, NewMessage, NewRule, Rule, RuleAction, RuleField, SearchCriteria,
    Security, ServerConfig, Template,
};
use rustlook_i18n::{tr, trf};
use std::path::Path;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_signatures_templates.sql"),
    include_str!("../migrations/0003_rules.sql"),
    include_str!("../migrations/0004_autoreply.sql"),
    include_str!("../migrations/0005_oauth.sql"),
    include_str!("../migrations/0006_calendar_contacts.sql"),
    include_str!("../migrations/0007_dav.sql"),
    include_str!("../migrations/0008_dav_google.sql"),
    include_str!("../migrations/0009_crypto.sql"),
    include_str!("../migrations/0010_spam.sql"),
    include_str!("../migrations/0011_labels.sql"),
    include_str!("../migrations/0012_threads.sql"),
    include_str!("../migrations/0013_tasks.sql"),
    include_str!("../migrations/0015_send_later.sql"),
    include_str!("../migrations/0016_feeds.sql"),
    include_str!("../migrations/0017_rule_label.sql"),
    include_str!("../migrations/0018_storage.sql"),
    include_str!("../migrations/0019_invitations.sql"),
    include_str!("../migrations/0020_event_reminders.sql"),
    include_str!("../migrations/0021_snooze.sql"),
    include_str!("../migrations/0022_aliases.sql"),
    include_str!("../migrations/0023_storage_key.sql"),
    include_str!("../migrations/0025_contact_groups.sql"),
    include_str!("../migrations/0026_receipts.sql"),
    include_str!("../migrations/0029_notes.sql"),
    include_str!("../migrations/0034_contact_details.sql"),
    include_str!("../migrations/0038_contact_photos.sql"),
    include_str!("../migrations/0032_task_relations.sql"),
    include_str!("../migrations/0033_search_filters.sql"),
    include_str!("../migrations/0030_sync_conflicts.sql"),
    include_str!("../migrations/0031_incremental_sync.sql"),
    include_str!("../migrations/0036_notification_rules.sql"),
    include_str!("../migrations/0037_webhooks.sql"),
];

/// Schema version that creates the address book (`0006_calendar_contacts.sql`).
const CONTACTS_VERSION: usize = 6;
/// Schema version that creates the labels (`0011_labels.sql`).
const LABELS_VERSION: usize = 11;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", trf!("SQLite error: {0}", .0))]
    Sqlite(#[from] rusqlite::Error),
    #[error("{}", tr("wrong encryption key or damaged database"))]
    BadKey,
    #[error("{}", tr("not found"))]
    NotFound,
    #[error("{}", trf!("already exists: {0}", .0))]
    Conflict(String),
    #[error("{}", trf!("corrupt data in the database: {0}", .0))]
    Corrupt(String),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Store {
    conn: Connection,
    /// Called when something of a calendar or address book changes here.
    on_pim_change: Option<Box<dyn Fn() + Send>>,
}

/// API token (the secret is never stored in the clear).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiToken {
    pub id: i64,
    pub name: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

/// IMAP sync state of a folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FolderSync {
    pub uidvalidity: Option<u32>,
    pub uidnext: Option<u32>,
    /// HIGHESTMODSEQ up to which the local copy is up to date. `None`: compare everything.
    pub modseq: Option<u64>,
}

impl Store {
    /// Opens (or creates) the encrypted database at `path` with the key `key`. The key must come
    /// from the system keyring, never from disk.
    pub fn open(path: impl AsRef<Path>, key: &str) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "key", key)?;
        // With a wrong key, the first read fails.
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
            .map_err(|_| Error::BadKey)?;
        Self::init(conn)
    }

    /// In-memory database, unencrypted (tests).
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        let mut store = Self { conn, on_pim_change: None };
        store.migrate()?;
        store.watch_for_webhooks()?;
        Ok(store)
    }

    /// `f` is called every time an event, task or contact is added, changed or deleted here (not
    /// when it comes from the server), with the database still in use: it must return at once.
    pub fn on_pim_change(&mut self, f: impl Fn() + Send + 'static) {
        self.on_pim_change = Some(Box::new(f));
    }

    pub(crate) fn pim_changed(&self) {
        if let Some(f) = &self.on_pim_change {
            f();
        }
    }

    fn migrate(&mut self) -> Result<()> {
        let current = self.schema_version()? as usize;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            // A new database gets its built-in names in the user's language.
            if i + 1 == CONTACTS_VERSION {
                tx.execute("UPDATE address_books SET name = ?1", [tr("Contacts")])?;
            }
            if i + 1 == LABELS_VERSION {
                for (name, _, keyword) in rustlook_core::labels::DEFAULT_LABELS {
                    tx.execute(
                        "UPDATE labels SET name = ?1 WHERE keyword = ?2",
                        [tr(name), keyword],
                    )?;
                }
            }
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i64> {
        Ok(self.conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    // ---------- Accounts ----------

    pub fn create_account(&self, a: &NewAccount) -> Result<Account> {
        self.conn
            .execute(
                "INSERT INTO accounts (display_name, email,
                imap_host, imap_port, imap_security, imap_username,
                smtp_host, smtp_port, smtp_security, smtp_username, auth)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    a.display_name,
                    a.email,
                    a.imap.host,
                    a.imap.port,
                    a.imap.security.as_str(),
                    a.imap.username,
                    a.smtp.host,
                    a.smtp.port,
                    a.smtp.security.as_str(),
                    a.smtp.username,
                    a.auth.to_db(),
                ],
            )
            .map_err(|e| match e.sqlite_error_code() {
                Some(rusqlite::ErrorCode::ConstraintViolation) => {
                    Error::Conflict(trf!("account {}", a.email))
                }
                _ => e.into(),
            })?;
        self.account(self.conn.last_insert_rowid())
    }

    pub fn account(&self, id: i64) -> Result<Account> {
        self.conn
            .query_row(&format!("{ACCOUNT_SELECT} WHERE id = ?1"), [id], row_to_account)
            .optional()?
            .ok_or(Error::NotFound)?
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut st = self.conn.prepare(&format!("{ACCOUNT_SELECT} ORDER BY id"))?;
        let rows = st.query_map([], row_to_account)?;
        rows.map(|r| r.map_err(Error::from).and_then(|x| x)).collect()
    }

    /// Changes the data of an account. Its local mail is kept.
    pub fn update_account(&self, id: i64, a: &NewAccount) -> Result<Account> {
        let n = self
            .conn
            .execute(
                "UPDATE accounts SET display_name = ?2, email = ?3,
                imap_host = ?4, imap_port = ?5, imap_security = ?6, imap_username = ?7,
                smtp_host = ?8, smtp_port = ?9, smtp_security = ?10, smtp_username = ?11,
                auth = ?12
             WHERE id = ?1",
                params![
                    id,
                    a.display_name,
                    a.email,
                    a.imap.host,
                    a.imap.port,
                    a.imap.security.as_str(),
                    a.imap.username,
                    a.smtp.host,
                    a.smtp.port,
                    a.smtp.security.as_str(),
                    a.smtp.username,
                    a.auth.to_db(),
                ],
            )
            .map_err(|e| match e.sqlite_error_code() {
                Some(rusqlite::ErrorCode::ConstraintViolation) => {
                    Error::Conflict(trf!("account {}", a.email))
                }
                _ => e.into(),
            })?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        self.account(id)
    }

    /// Account signature; empty or `None` removes it.
    pub fn set_signature(&self, account_id: i64, signature: Option<&str>) -> Result<()> {
        let sig = signature.map(str::trim_end).filter(|s| !s.trim().is_empty());
        match self
            .conn
            .execute("UPDATE accounts SET signature = ?2 WHERE id = ?1", params![account_id, sig])?
        {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    // ---------- Auto-reply ----------

    pub fn autoreply(&self, account_id: i64) -> Result<AutoReply> {
        self.account(account_id)?;
        let row = self
            .conn
            .query_row(
                "SELECT enabled, subject, body, until FROM autoreplies WHERE account_id = ?1",
                [account_id],
                |r| {
                    let until: Option<String> = r.get(3)?;
                    Ok(AutoReply {
                        enabled: r.get(0)?,
                        subject: r.get(1)?,
                        body: r.get(2)?,
                        until: until.and_then(|u| u.parse().ok()),
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    pub fn set_autoreply(&self, account_id: i64, a: &AutoReply) -> Result<()> {
        self.account(account_id)?;
        if a.enabled && a.body.trim().is_empty() {
            return Err(Error::Invalid(tr("enter the text of the auto-reply").into()));
        }
        self.conn.execute(
            "INSERT INTO autoreplies (account_id, enabled, subject, body, until)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (account_id) DO UPDATE SET enabled = excluded.enabled,
                subject = excluded.subject, body = excluded.body, until = excluded.until",
            params![account_id, a.enabled, a.subject, a.body, a.until.map(|d| d.to_string())],
        )?;
        // Turning it back on replies to everyone again.
        if a.enabled {
            self.conn.execute("DELETE FROM autoreply_log WHERE account_id = ?1", [account_id])?;
        }
        Ok(())
    }

    /// Date (RFC 3339) of the last auto-reply to that sender.
    pub fn autoreply_last_sent(&self, account_id: i64, email: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT sent_at FROM autoreply_log WHERE account_id = ?1 AND email = ?2",
                params![account_id, email.to_lowercase()],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn log_autoreply(&self, account_id: i64, email: &str, sent_at: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO autoreply_log (account_id, email, sent_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (account_id, email) DO UPDATE SET sent_at = excluded.sent_at",
            params![account_id, email.to_lowercase(), sent_at],
        )?;
        Ok(())
    }

    // ---------- Rules ----------

    pub fn rules(&self) -> Result<Vec<Rule>> {
        let mut st = self.conn.prepare(
            "SELECT id, name, account_id, field, contains, action, target_folder_id, enabled, label_id
             FROM rules ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            let field: String = r.get(3)?;
            let action: String = r.get(5)?;
            Ok((
                (r.get(0)?, r.get(1)?, r.get(2)?, field, r.get(4)?, action, r.get(6)?, r.get(7)?),
                r.get(8)?,
            ))
        })?;
        rows.map(|r| {
            let (
                (id, name, account_id, field, contains, action, target_folder_id, enabled),
                label_id,
            ) = r?;
            Ok(Rule {
                id,
                rule: NewRule {
                    name,
                    account_id,
                    field: RuleField::parse(&field).ok_or(Error::Corrupt(field))?,
                    contains,
                    action: RuleAction::parse(&action).ok_or(Error::Corrupt(action))?,
                    target_folder_id,
                    label_id,
                },
                enabled,
            })
        })
        .collect()
    }

    pub fn add_rule(&self, r: &NewRule) -> Result<Rule> {
        r.validate().map_err(|e| match e {
            rustlook_core::Error::Invalid(m) | rustlook_core::Error::NotFound(m) => {
                Error::Invalid(m)
            }
        })?;
        if let (Some(acc), Some(f)) = (r.account_id, r.target_folder_id)
            && self.folder(f)?.account_id != acc
        {
            return Err(Error::Invalid(tr("the folder does not belong to that account").into()));
        }
        if let Some(l) = r.label_id
            && self.label(l).is_err()
        {
            return Err(Error::Invalid(tr("the label does not exist").into()));
        }
        self.conn.execute(
            "INSERT INTO rules (name, account_id, field, contains, action, target_folder_id, label_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                r.name.trim(),
                r.account_id,
                r.field.as_str(),
                r.contains.trim(),
                r.action.as_str(),
                r.target_folder_id,
                r.label_id
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.rules()?.into_iter().find(|x| x.id == id).ok_or(Error::NotFound)
    }

    pub fn set_rule_enabled(&self, id: i64, enabled: bool) -> Result<()> {
        match self
            .conn
            .execute("UPDATE rules SET enabled = ?2 WHERE id = ?1", params![id, enabled])?
        {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    pub fn delete_rule(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM rules WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    // ---------- Templates ----------

    pub fn templates(&self) -> Result<Vec<Template>> {
        let mut st =
            self.conn.prepare("SELECT id, name, subject, body FROM templates ORDER BY name")?;
        let rows = st.query_map([], |r| {
            Ok(Template { id: r.get(0)?, name: r.get(1)?, subject: r.get(2)?, body: r.get(3)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Creates the template or, if there is already one with that name, replaces it.
    pub fn save_template(&self, name: &str, subject: &str, body: &str) -> Result<Template> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Invalid(tr("the template needs a name").into()));
        }
        let id = self.conn.query_row(
            "INSERT INTO templates (name, subject, body) VALUES (?1, ?2, ?3)
             ON CONFLICT (name) DO UPDATE SET subject = excluded.subject, body = excluded.body
             RETURNING id",
            params![name, subject, body],
            |r| r.get(0),
        )?;
        Ok(Template { id, name: name.into(), subject: subject.into(), body: body.into() })
    }

    pub fn delete_template(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM templates WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    pub fn delete_account(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM accounts WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    // ---------- Folders ----------

    /// Inserts or updates a folder by (account, path) and returns its id.
    pub fn upsert_folder(
        &self,
        account_id: i64,
        path: &str,
        name: &str,
        role: Option<FolderRole>,
    ) -> Result<i64> {
        Ok(self.conn.query_row(
            "INSERT INTO folders (account_id, path, name, role) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (account_id, path) DO UPDATE SET name = excluded.name, role = excluded.role
             RETURNING id",
            params![account_id, path, name, role.map(FolderRole::as_str)],
            |r| r.get(0),
        )?)
    }

    /// Folders of an account: the inbox first, then the special ones, then the rest.
    pub fn folders(&self, account_id: i64) -> Result<Vec<Folder>> {
        let mut st = self.conn.prepare(&format!(
            "{FOLDER_SELECT} WHERE f.account_id = ?1 GROUP BY f.id
             ORDER BY f.role IS NOT 'inbox', f.role IS NULL, f.path"
        ))?;
        let rows = st.query_map([account_id], row_to_folder)?;
        rows.map(|r| r.map_err(Error::from).and_then(|x| x)).collect()
    }

    pub fn folder(&self, id: i64) -> Result<Folder> {
        self.conn
            .query_row(
                &format!("{FOLDER_SELECT} WHERE f.id = ?1 GROUP BY f.id"),
                [id],
                row_to_folder,
            )
            .optional()?
            .ok_or(Error::NotFound)?
    }

    /// Stored IMAP sync state of the folder.
    pub fn folder_sync_state(&self, folder_id: i64) -> Result<FolderSync> {
        self.conn
            .query_row(
                "SELECT uidvalidity, uidnext, modseq FROM folders WHERE id = ?1",
                [folder_id],
                |r| {
                    Ok(FolderSync {
                        uidvalidity: r.get(0)?,
                        uidnext: r.get(1)?,
                        // 63 bits at most (RFC 7162).
                        modseq: r.get::<_, Option<i64>>(2)?.map(|m| m as u64),
                    })
                },
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn set_folder_sync_state(&self, folder_id: i64, state: FolderSync) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET uidvalidity = ?2, uidnext = ?3, modseq = ?4 WHERE id = ?1",
            params![folder_id, state.uidvalidity, state.uidnext, state.modseq.map(|m| m as i64)],
        )?;
        Ok(())
    }

    /// Messages stored in the folder.
    pub fn folder_message_count(&self, folder_id: i64) -> Result<u32> {
        Ok(self.conn.query_row(
            "SELECT count(*) FROM messages WHERE folder_id = ?1",
            [folder_id],
            |r| r.get(0),
        )?)
    }

    /// Deletes every local message in a folder (e.g. if UIDVALIDITY changes).
    pub fn clear_folder(&self, folder_id: i64) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM messages WHERE folder_id = ?1", [folder_id])?)
    }

    /// Deletes the account's local folders that no longer exist on the server.
    pub fn delete_folders_except(&self, account_id: i64, keep: &[i64]) -> Result<usize> {
        let mut st = self.conn.prepare("SELECT id FROM folders WHERE account_id = ?1")?;
        let ids: Vec<i64> =
            st.query_map([account_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let mut n = 0;
        for id in ids.into_iter().filter(|id| !keep.contains(id)) {
            n += self.conn.execute("DELETE FROM folders WHERE id = ?1", [id])?;
        }
        Ok(n)
    }

    /// (local id, UID, flags) of the messages stored in the folder.
    pub fn local_uids(&self, folder_id: i64) -> Result<Vec<(i64, u32, Flags)>> {
        let mut st = self.conn.prepare(
            "SELECT id, uid, seen, flagged, answered, draft FROM messages WHERE folder_id = ?1",
        )?;
        let rows = st.query_map([folder_id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                Flags {
                    seen: r.get(2)?,
                    flagged: r.get(3)?,
                    answered: r.get(4)?,
                    draft: r.get(5)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---------- Messages ----------

    /// Stores a message (or replaces it if the same UID already exists) and indexes it.
    pub fn upsert_message(&mut self, folder_id: i64, m: &NewMessage) -> Result<i64> {
        let tx = self.conn.transaction()?;
        let snippet = make_snippet(m.body_text.as_deref().unwrap_or(""));
        tx.execute(
            "DELETE FROM messages WHERE folder_id = ?1 AND uid = ?2",
            params![folder_id, m.uid],
        )?;
        tx.execute(
            "INSERT INTO messages (folder_id, uid, message_id, in_reply_to, subject,
                from_name, from_email, date, seen, flagged, answered, draft, size, snippet, refs)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                folder_id,
                m.uid,
                m.message_id,
                m.in_reply_to,
                m.subject,
                m.from.as_ref().and_then(|a| a.name.clone()),
                m.from.as_ref().map(|a| a.email.clone()),
                m.date.to_rfc3339(),
                m.flags.seen,
                m.flags.flagged,
                m.flags.answered,
                m.flags.draft,
                m.size,
                snippet,
                m.references.join(" "),
            ],
        )?;
        let id = tx.last_insert_rowid();
        for r in m.references.iter().chain(&m.in_reply_to).filter(|r| !r.is_empty()) {
            tx.execute(
                "INSERT OR IGNORE INTO message_refs (message_id, ref) VALUES (?1, ?2)",
                params![id, r],
            )?;
        }
        for (kind, list) in [("to", &m.to), ("cc", &m.cc)] {
            for (pos, a) in list.iter().enumerate() {
                tx.execute(
                    "INSERT INTO message_addresses (message_id, kind, position, name, email)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, kind, pos as i64, a.name, a.email],
                )?;
            }
        }
        if m.body_text.is_some() || m.body_html.is_some() || m.raw.is_some() {
            tx.execute(
                "INSERT INTO message_bodies (message_id, text, html, raw) VALUES (?1, ?2, ?3, ?4)",
                params![id, m.body_text, m.body_html, m.raw],
            )?;
        }
        for a in &m.attachments {
            tx.execute(
                "INSERT INTO attachments (message_id, filename, content_type, size, content_id, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, a.filename, a.content_type, a.data.len() as i64, a.content_id, a.data],
            )?;
        }
        for k in &m.keywords {
            tx.execute(
                "INSERT OR IGNORE INTO message_keywords (message_id, keyword) VALUES (?1, ?2)",
                params![id, k],
            )?;
        }
        let sender = m.from.as_ref().map(fmt_address).unwrap_or_default();
        let recipients = m.to.iter().chain(&m.cc).map(fmt_address).collect::<Vec<_>>().join(", ");
        tx.execute(
            "INSERT INTO messages_fts (rowid, subject, sender, recipients, body)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, m.subject, sender, recipients, m.body_text.as_deref().unwrap_or("")],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Messages in a folder, from newest to oldest.
    pub fn messages(&self, folder_id: i64, limit: i64, offset: i64) -> Result<Vec<MessageSummary>> {
        let mut st = self.conn.prepare(&format!(
            "{MESSAGE_SELECT} WHERE m.folder_id = ?1 AND m.snoozed_until IS NULL
             ORDER BY COALESCE(m.returned_at, m.date) DESC, m.id DESC LIMIT ?2 OFFSET ?3"
        ))?;
        let rows: Vec<_> = st
            .query_map(params![folder_id, limit, offset], row_to_summary)?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|s| self.with_addresses(s?)).collect()
    }

    /// Unified inbox: messages of the folders with that role in all accounts.
    pub fn messages_by_role(
        &self,
        role: FolderRole,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<MessageSummary>> {
        let mut st = self.conn.prepare(&format!(
            "{MESSAGE_SELECT} JOIN folders f ON f.id = m.folder_id
             WHERE f.role = ?1 AND m.snoozed_until IS NULL
             ORDER BY COALESCE(m.returned_at, m.date) DESC, m.id DESC LIMIT ?2 OFFSET ?3"
        ))?;
        let rows: Vec<_> = st
            .query_map(params![role.as_str(), limit, offset], row_to_summary)?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|s| self.with_addresses(s?)).collect()
    }

    /// Unread messages of the folders with that role in all accounts.
    pub fn unread_by_role(&self, role: FolderRole) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM messages m JOIN folders f ON f.id = m.folder_id
             WHERE f.role = ?1 AND m.seen = 0 AND m.snoozed_until IS NULL",
            [role.as_str()],
            |r| r.get(0),
        )?)
    }

    pub fn message(&self, id: i64) -> Result<MessageSummary> {
        let s = self
            .conn
            .query_row(&format!("{MESSAGE_SELECT} WHERE m.id = ?1"), [id], row_to_summary)
            .optional()?
            .ok_or(Error::NotFound)??;
        self.with_addresses(s)
    }

    /// Messages of the account with that Message-ID (it can be in several folders).
    pub fn find_by_message_id(
        &self,
        account_id: i64,
        message_id: &str,
    ) -> Result<Vec<(i64, Flags)>> {
        let mut st = self.conn.prepare(
            "SELECT m.id, m.seen, m.flagged, m.answered, m.draft FROM messages m
             JOIN folders f ON f.id = m.folder_id
             WHERE f.account_id = ?1 AND m.message_id = ?2",
        )?;
        let rows = st.query_map(params![account_id, message_id], |r| {
            Ok((
                r.get(0)?,
                Flags {
                    seen: r.get(1)?,
                    flagged: r.get(2)?,
                    answered: r.get(3)?,
                    draft: r.get(4)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Message-ID of a stored message, if it has one.
    pub fn message_id_header(&self, id: i64) -> Result<Option<String>> {
        let found = self
            .conn
            .query_row("SELECT message_id FROM messages WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        Ok(found.flatten())
    }

    /// Attachments of a message (without content), including embedded images.
    pub fn attachments(&self, message_id: i64) -> Result<Vec<Attachment>> {
        let mut st = self.conn.prepare(
            "SELECT id, message_id, filename, content_type, size, content_id,
                    data IS NULL AND remote_key IS NOT NULL
             FROM attachments WHERE message_id = ?1 ORDER BY id",
        )?;
        let rows = st.query_map([message_id], row_to_attachment)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One attachment with its content, or `None` if it is only in the S3 storage.
    pub fn attachment_data(&self, id: i64) -> Result<(Attachment, Option<Vec<u8>>)> {
        self.conn
            .query_row(
                "SELECT id, message_id, filename, content_type, size, content_id,
                        data IS NULL AND remote_key IS NOT NULL, data
                 FROM attachments WHERE id = ?1",
                [id],
                |r| {
                    let a = row_to_attachment(r)?;
                    let data: Option<Vec<u8>> = r.get(7)?;
                    let data = if a.remote { None } else { Some(data.unwrap_or_default()) };
                    Ok((a, data))
                },
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    /// Full raw message (RFC 5322), if it has been downloaded.
    pub fn message_raw(&self, id: i64) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row("SELECT raw FROM message_bodies WHERE message_id = ?1", [id], |r| r.get(0))
            .optional()?
            .flatten())
    }

    pub fn message_body(&self, id: i64) -> Result<Option<MessageBody>> {
        Ok(self
            .conn
            .query_row("SELECT text, html FROM message_bodies WHERE message_id = ?1", [id], |r| {
                Ok(MessageBody { text: r.get(0)?, html: r.get(1)? })
            })
            .optional()?)
    }

    pub fn set_flags(&self, id: i64, flags: Flags) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE messages SET seen = ?2, flagged = ?3, answered = ?4, draft = ?5 WHERE id = ?1",
            params![id, flags.seen, flags.flagged, flags.answered, flags.draft],
        )?;
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    pub fn delete_message(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM messages WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Full-text search. `query` is free text from the user: it is turned into quoted terms to
    /// avoid FTS5 syntax errors. Each term allows prefix matching.
    pub fn search(
        &self,
        query: &str,
        account_id: Option<i64>,
        limit: i64,
    ) -> Result<Vec<MessageSummary>> {
        if to_fts_query(query).is_empty() {
            return Ok(Vec::new());
        }
        let c = SearchCriteria {
            query: query.into(),
            account_id,
            include_trash: true,
            ..Default::default()
        };
        self.search_with(&c, limit)
    }

    pub(crate) fn with_addresses(&self, mut s: MessageSummary) -> Result<MessageSummary> {
        let mut st = self.conn.prepare_cached(
            "SELECT kind, name, email FROM message_addresses
             WHERE message_id = ?1 ORDER BY kind, position",
        )?;
        let mut rows = st.query([s.id])?;
        while let Some(r) = rows.next()? {
            let kind: String = r.get(0)?;
            let a = Address { name: r.get(1)?, email: r.get(2)? };
            match kind.as_str() {
                "to" => s.to.push(a),
                "cc" => s.cc.push(a),
                _ => {}
            }
        }
        s.labels = self.message_labels(s.id)?;
        Ok(s)
    }

    // ---------- API tokens ----------

    /// Stores the hash of a token and returns its id.
    pub fn add_api_token(&self, name: &str, token: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO api_tokens (name, token_sha256) VALUES (?1, ?2)",
            params![name, sha256_hex(token)],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Stored tokens (without the secret): (id, name, created, last used).
    pub fn api_tokens(&self) -> Result<Vec<ApiToken>> {
        let mut st = self
            .conn
            .prepare("SELECT id, name, created_at, last_used_at FROM api_tokens ORDER BY id")?;
        let rows = st.query_map([], |r| {
            Ok(ApiToken {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
                last_used_at: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Revokes a token. The webhooks it set up stop too: it must not leave a way out for the data.
    pub fn delete_api_token(&self, id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.stop_token_webhooks(id)?;
        if tx.execute("DELETE FROM api_tokens WHERE id = ?1", [id])? == 0 {
            return Err(Error::NotFound);
        }
        Ok(tx.commit()?)
    }

    /// Checks a token by looking up its hash (the secret is never stored in the clear).
    /// Returns its id.
    pub fn verify_api_token(&self, token: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "UPDATE api_tokens SET last_used_at = strftime('%Y-%m-%dT%H:%M:%SZ','now')
                 WHERE token_sha256 = ?1 RETURNING id",
                [sha256_hex(token)],
                |r| r.get(0),
            )
            .optional()?)
    }
}

const ACCOUNT_SELECT: &str = "SELECT id, display_name, email,
    imap_host, imap_port, imap_security, imap_username,
    smtp_host, smtp_port, smtp_security, smtp_username, signature, auth FROM accounts";

const FOLDER_SELECT: &str = "SELECT f.id, f.account_id, f.path, f.name, f.role,
    COALESCE(SUM(m.seen = 0 AND m.snoozed_until IS NULL), 0),
    COUNT(CASE WHEN m.snoozed_until IS NULL THEN m.id END)
    FROM folders f LEFT JOIN messages m ON m.folder_id = f.id";

pub(crate) const MESSAGE_SELECT: &str = "SELECT m.id, m.folder_id, m.uid, m.message_id, m.subject,
    m.from_name, m.from_email, m.date, m.seen, m.flagged, m.answered, m.draft, m.size, m.snippet,
    EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = m.id AND a.content_id IS NULL),
    m.in_reply_to, m.refs, m.snoozed_until, m.returned_at
    FROM messages m";

fn row_to_account(r: &Row) -> rusqlite::Result<Result<Account>> {
    let sec = |s: String| Security::parse(&s).ok_or(Error::Corrupt(s));
    let (imap_sec, smtp_sec) = match (sec(r.get(5)?), sec(r.get(9)?)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Ok(Err(e)),
    };
    let auth_s: String = r.get(12)?;
    let Some(auth) = AuthMethod::from_db(&auth_s) else { return Ok(Err(Error::Corrupt(auth_s))) };
    Ok(Ok(Account {
        id: r.get(0)?,
        display_name: r.get(1)?,
        email: r.get(2)?,
        imap: ServerConfig {
            host: r.get(3)?,
            port: r.get(4)?,
            security: imap_sec,
            username: r.get(6)?,
        },
        smtp: ServerConfig {
            host: r.get(7)?,
            port: r.get(8)?,
            security: smtp_sec,
            username: r.get(10)?,
        },
        signature: r.get(11)?,
        auth,
    }))
}

fn row_to_folder(r: &Row) -> rusqlite::Result<Result<Folder>> {
    let role = match r.get::<_, Option<String>>(4)? {
        None => None,
        Some(s) => match FolderRole::parse(&s) {
            Some(x) => Some(x),
            None => return Ok(Err(Error::Corrupt(s))),
        },
    };
    Ok(Ok(Folder {
        id: r.get(0)?,
        account_id: r.get(1)?,
        path: r.get(2)?,
        name: r.get(3)?,
        role,
        unread_count: r.get(5)?,
        total_count: r.get(6)?,
    }))
}

pub(crate) fn row_to_summary(r: &Row) -> rusqlite::Result<Result<MessageSummary>> {
    let date: String = r.get(7)?;
    let date = match DateTime::parse_from_rfc3339(&date) {
        Ok(d) => d.with_timezone(&Utc),
        Err(_) => return Ok(Err(Error::Corrupt(date))),
    };
    let optional = |s: Option<String>| -> std::result::Result<_, Error> {
        let Some(s) = s else { return Ok(None) };
        let d = DateTime::parse_from_rfc3339(&s).map_err(|_| Error::Corrupt(s))?;
        Ok(Some(d.with_timezone(&Utc)))
    };
    let (snoozed_until, returned_at) = match (optional(r.get(17)?), optional(r.get(18)?)) {
        (Ok(s), Ok(b)) => (s, b),
        (Err(e), _) | (_, Err(e)) => return Ok(Err(e)),
    };
    let from_email: Option<String> = r.get(6)?;
    let from_name: Option<String> = r.get(5)?;
    Ok(Ok(MessageSummary {
        id: r.get(0)?,
        folder_id: r.get(1)?,
        uid: r.get(2)?,
        message_id: r.get(3)?,
        in_reply_to: r.get(15)?,
        references: r.get::<_, String>(16)?.split_whitespace().map(str::to_string).collect(),
        subject: r.get(4)?,
        from: from_email.map(|email| Address { name: from_name, email }),
        to: Vec::new(),
        cc: Vec::new(),
        date,
        flags: Flags {
            seen: r.get(8)?,
            flagged: r.get(9)?,
            answered: r.get(10)?,
            draft: r.get(11)?,
        },
        size: r.get(12)?,
        snippet: r.get(13)?,
        has_attachments: r.get(14)?,
        labels: Vec::new(),
        snoozed_until,
        returned_at,
    }))
}

fn row_to_attachment(r: &Row) -> rusqlite::Result<Attachment> {
    Ok(Attachment {
        id: r.get(0)?,
        message_id: r.get(1)?,
        filename: r.get(2)?,
        content_type: r.get(3)?,
        size: r.get(4)?,
        content_id: r.get(5)?,
        remote: r.get(6)?,
    })
}

fn fmt_address(a: &Address) -> String {
    match &a.name {
        Some(n) => format!("{n} <{}>", a.email),
        None => a.email.clone(),
    }
}

fn make_snippet(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(200).collect()
}

/// Turns free text into a safe FTS5 query: `"term1"* "term2"*`. `from:`, `to:`, `subject:`
/// and `body:` (or their Spanish forms) restrict the term to that column.
pub(crate) fn to_fts_query(input: &str) -> String {
    input
        .split_whitespace()
        .filter_map(|t| {
            let (column, term) = match t.split_once(':') {
                Some((prefix, rest)) => match fts_column(prefix) {
                    Some(col) => (Some(col), rest),
                    None => (None, t),
                },
                None => (None, t),
            };
            let term = term.replace('"', "");
            if term.is_empty() {
                return None;
            }
            Some(match column {
                Some(col) => format!("{col} : \"{term}\"*"),
                None => format!("\"{term}\"*"),
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Like [`to_fts_query`], with every word in the same column.
pub(crate) fn fts_terms(column: &str, words: &str) -> String {
    words
        .split_whitespace()
        .map(|w| w.replace('"', ""))
        // Without letters or digits there is nothing to look for (e.g. the "-" in "Ana - Acme").
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("{column} : \"{w}\"*"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn fts_column(prefix: &str) -> Option<&'static str> {
    Some(match prefix.to_lowercase().as_str() {
        "de" | "from" => "sender",
        "para" | "to" => "recipients",
        "asunto" | "subject" => "subject",
        "cuerpo" | "body" => "body",
        _ => return None,
    })
}

fn sha256_hex(s: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

mod aliases;
mod archive;
mod conflicts;
pub use archive::ArchiveCandidate;
mod backup;
pub use backup::{
    BackupExtras, BackupSecret, BackupSummary, back_up_file, read_backup, unpack_backup,
};
mod contact_groups;
mod dav;
mod duplicates;
mod import;
mod invitations;
pub use conflicts::{Gone, Saved};
pub use crypto::NewCryptoKey;
pub use dav::{CollectionState, DavCollection, SyncItem, Tombstone};
pub use feeds::{FeedMeta, NewFeedItem};
pub use flags::PendingFlags;
pub use invitations::InvitationRecord;
pub use pim_files::BulkAdded;
mod crypto;
mod feeds;
mod flags;
mod folders;
mod labels;
mod notes;
mod notifications;
mod photos;
mod pim;
mod pim_files;
mod receipts;
mod reminders;
mod schedule;
mod snooze;
mod spam;
mod storage;
mod task_lists;
mod tasks;
mod threads;
mod webhooks;
pub use notes::NoteFilter;
pub use task_lists::task_list_name;
pub use tasks::TaskFilter;
pub use webhooks::{WebhookData, WebhookDelivery, WebhookSource};

#[cfg(test)]
mod tests;
