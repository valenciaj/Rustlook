// SPDX-License-Identifier: GPL-3.0-or-later
//! What is in the S3 storage: uploaded attachments and files shared with a link.

use crate::{Error, Result, Store};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Row, params};
use rustlook_core::SharedFile;

fn ts(d: DateTime<Utc>) -> String {
    d.to_rfc3339_opts(SecondsFormat::Secs, true)
}

const SHARED_COLS: &str = "id, key, filename, size, url, created_at, expires_at";

fn shared_row(r: &Row) -> rusqlite::Result<SharedFile> {
    Ok(SharedFile {
        id: r.get(0)?,
        key: r.get(1)?,
        filename: r.get(2)?,
        size: r.get(3)?,
        url: r.get(4)?,
        created_at: r.get(5)?,
        expires_at: r.get(6)?,
    })
}

impl Store {
    // ---- Attachments ----

    /// Attachments not uploaded yet of at least `min_size` bytes, newest first. Embedded images
    /// and drafts (which change all the time) are left out.
    pub fn attachments_to_upload(&self, min_size: i64) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT a.id FROM attachments a
             JOIN messages m ON m.id = a.message_id
             JOIN folders f ON f.id = m.folder_id
             WHERE a.remote_key IS NULL AND a.content_id IS NULL AND a.data IS NOT NULL
               AND a.size >= ?1 AND a.size > 0 AND f.role IS NOT 'drafts'
             ORDER BY m.date DESC, a.id",
        )?;
        let rows = st.query_map([min_size], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn attachment_remote_key(&self, id: i64) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT remote_key FROM attachments WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn set_attachment_remote_key(&self, id: i64, key: &str) -> Result<()> {
        match self
            .conn
            .execute("UPDATE attachments SET remote_key = ?2 WHERE id = ?1", params![id, key])?
        {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Messages with uploaded attachments that are still on this computer too.
    pub fn messages_with_local_copies(&self) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT DISTINCT message_id FROM attachments
             WHERE remote_key IS NOT NULL AND data IS NOT NULL",
        )?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Removes the local copy of the uploaded attachments of a message. The raw message contains
    /// them as well: it is removed too unless `keep_raw` (signed messages need it).
    pub fn drop_local_copies(&mut self, message_id: i64, keep_raw: bool) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE attachments SET data = NULL WHERE message_id = ?1 AND remote_key IS NOT NULL",
            [message_id],
        )?;
        if !keep_raw {
            tx.execute("UPDATE message_bodies SET raw = NULL WHERE message_id = ?1", [message_id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Objects nobody uses any more. Those in use again are forgotten.
    pub fn remote_trash(&self) -> Result<Vec<String>> {
        self.conn.execute(
            "DELETE FROM remote_trash WHERE key IN
                (SELECT remote_key FROM attachments WHERE remote_key IS NOT NULL)",
            [],
        )?;
        let mut st = self.conn.prepare("SELECT key FROM remote_trash")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn forget_remote_trash(&self, key: &str) -> Result<()> {
        self.conn.execute("DELETE FROM remote_trash WHERE key = ?1", [key])?;
        Ok(())
    }

    // ---- Shared files ----

    pub fn add_shared_file(
        &self,
        key: &str,
        filename: &str,
        size: i64,
        url: &str,
        now: DateTime<Utc>,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<SharedFile> {
        self.conn.execute(
            "INSERT INTO shared_files (key, filename, size, url, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![key, filename, size, url, ts(now), expires_at.map(ts)],
        )?;
        self.shared_file(self.conn.last_insert_rowid())
    }

    /// Shared files, newest first.
    pub fn shared_files(&self) -> Result<Vec<SharedFile>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {SHARED_COLS} FROM shared_files ORDER BY id DESC"))?;
        let rows = st.query_map([], shared_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn shared_file(&self, id: i64) -> Result<SharedFile> {
        self.conn
            .query_row(
                &format!("SELECT {SHARED_COLS} FROM shared_files WHERE id = ?1"),
                [id],
                shared_row,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn set_shared_link(
        &self,
        id: i64,
        url: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<SharedFile> {
        self.conn.execute(
            "UPDATE shared_files SET url = ?2, expires_at = ?3 WHERE id = ?1",
            params![id, url, expires_at.map(ts)],
        )?;
        self.shared_file(id)
    }

    pub fn delete_shared_file(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM shared_files WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }
}
