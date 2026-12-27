// SPDX-License-Identifier: GPL-3.0-or-later
//! Labels (IMAP keywords of each message) and virtual folders.

use crate::{Error, MESSAGE_SELECT, Result, Store, fts_terms, row_to_summary, to_fts_query};
use chrono::{Local, NaiveDate, NaiveTime, Utc};
use rusqlite::{OptionalExtension, Row, ToSql, params, params_from_iter};
use rustlook_core::{
    Label, MessageSummary, NewLabel, NewSavedSearch, SavedSearch, SearchCriteria, keyword_for,
};
use std::collections::{BTreeSet, HashMap};

const LABEL_COLS: &str = "id, name, color, keyword, position";
const SEARCH_COLS: &str = "id, name, query, account_id, label_id, unread_only, flagged_only,
    attachments_only, newer_than_days, include_trash, position, sender, recipient, date_from,
    date_to, min_size, max_size";

fn row_to_label(r: &Row) -> rusqlite::Result<Label> {
    Ok(Label {
        id: r.get(0)?,
        name: r.get(1)?,
        color: r.get(2)?,
        keyword: r.get(3)?,
        position: r.get(4)?,
    })
}

fn row_to_search(r: &Row) -> rusqlite::Result<SavedSearch> {
    Ok(SavedSearch {
        id: r.get(0)?,
        name: r.get(1)?,
        criteria: SearchCriteria {
            query: r.get(2)?,
            account_id: r.get(3)?,
            label_id: r.get(4)?,
            unread_only: r.get(5)?,
            flagged_only: r.get(6)?,
            attachments_only: r.get(7)?,
            newer_than_days: r.get(8)?,
            include_trash: r.get(9)?,
            sender: r.get(11)?,
            recipient: r.get(12)?,
            date_from: r.get(13)?,
            date_to: r.get(14)?,
            min_size: r.get(15)?,
            max_size: r.get(16)?,
        },
        position: r.get(10)?,
    })
}

fn invalid(e: rustlook_core::Error) -> Error {
    Error::Invalid(e.to_string())
}

fn is_unique_violation(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation)
}

impl Store {
    // ---------- Labels ----------

    pub fn labels(&self) -> Result<Vec<Label>> {
        let mut st =
            self.conn.prepare(&format!("SELECT {LABEL_COLS} FROM labels ORDER BY position, id"))?;
        Ok(st.query_map([], row_to_label)?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn label(&self, id: i64) -> Result<Label> {
        self.conn
            .query_row(
                &format!("SELECT {LABEL_COLS} FROM labels WHERE id = ?1"),
                [id],
                row_to_label,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    /// Creates a label. The keyword is derived from the name; if another label already uses it, a
    /// number is appended.
    pub fn add_label(&self, l: &NewLabel) -> Result<Label> {
        let name = l.validate().map_err(invalid)?;
        let base = keyword_for(&name);
        let mut keyword = base.clone();
        let mut n = 2;
        while self
            .conn
            .query_row("SELECT 1 FROM labels WHERE keyword = ?1", [&keyword], |_| Ok(()))
            .optional()?
            .is_some()
        {
            keyword = format!("{base}_{n}");
            n += 1;
        }
        self.conn
            .execute(
                "INSERT INTO labels (name, color, keyword, position)
                 VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(position), 0) + 1 FROM labels))",
                params![name, l.color.to_lowercase(), keyword],
            )
            .map_err(|e| {
                if is_unique_violation(&e) { Error::Conflict(name.clone()) } else { e.into() }
            })?;
        self.label(self.conn.last_insert_rowid())
    }

    /// Changes name and colour. The keyword does not change, so messages that already have the
    /// label keep it.
    pub fn update_label(&self, id: i64, l: &NewLabel) -> Result<Label> {
        let name = l.validate().map_err(invalid)?;
        let n = self
            .conn
            .execute(
                "UPDATE labels SET name = ?2, color = ?3 WHERE id = ?1",
                params![id, name, l.color.to_lowercase()],
            )
            .map_err(|e| {
                if is_unique_violation(&e) { Error::Conflict(name.clone()) } else { e.into() }
            })?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        self.label(id)
    }

    /// Deletes the label. The keywords stay on the messages (and on the server): if it is created
    /// again with the same name, it reappears.
    pub fn delete_label(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM labels WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Ids of a message's labels, in the order of the label list.
    pub fn message_labels(&self, message_id: i64) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare_cached(
            "SELECT l.id FROM message_keywords k JOIN labels l ON l.keyword = k.keyword
             WHERE k.message_id = ?1 ORDER BY l.position, l.id",
        )?;
        Ok(st.query_map([message_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Keywords of a message (in lowercase).
    pub fn message_keywords(&self, message_id: i64) -> Result<BTreeSet<String>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT keyword FROM message_keywords WHERE message_id = ?1")?;
        let rows = st.query_map([message_id], |r| r.get::<_, String>(0))?;
        rows.map(|k| Ok(k?.to_lowercase())).collect()
    }

    /// Keywords of every message in a folder, by local id.
    pub fn folder_keywords(&self, folder_id: i64) -> Result<HashMap<i64, BTreeSet<String>>> {
        let mut st = self.conn.prepare(
            "SELECT k.message_id, k.keyword FROM message_keywords k
             JOIN messages m ON m.id = k.message_id WHERE m.folder_id = ?1",
        )?;
        let mut out: HashMap<i64, BTreeSet<String>> = HashMap::new();
        let mut rows = st.query([folder_id])?;
        while let Some(r) = rows.next()? {
            out.entry(r.get(0)?).or_default().insert(r.get::<_, String>(1)?.to_lowercase());
        }
        Ok(out)
    }

    /// Replaces the keywords of a message.
    pub fn set_keywords<S: AsRef<str>>(&self, message_id: i64, keywords: &[S]) -> Result<()> {
        if self
            .conn
            .query_row("SELECT 1 FROM messages WHERE id = ?1", [message_id], |_| Ok(()))
            .optional()?
            .is_none()
        {
            return Err(Error::NotFound);
        }
        self.conn.execute("DELETE FROM message_keywords WHERE message_id = ?1", [message_id])?;
        let mut st = self.conn.prepare_cached(
            "INSERT OR IGNORE INTO message_keywords (message_id, keyword) VALUES (?1, ?2)",
        )?;
        for k in keywords {
            st.execute(params![message_id, k.as_ref()])?;
        }
        Ok(())
    }

    // ---------- Virtual folders ----------

    pub fn saved_searches(&self) -> Result<Vec<SavedSearch>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {SEARCH_COLS} FROM saved_searches ORDER BY position, id"))?;
        Ok(st.query_map([], row_to_search)?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn saved_search(&self, id: i64) -> Result<SavedSearch> {
        self.conn
            .query_row(
                &format!("SELECT {SEARCH_COLS} FROM saved_searches WHERE id = ?1"),
                [id],
                row_to_search,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn add_saved_search(&self, s: &NewSavedSearch) -> Result<SavedSearch> {
        let name = s.validate().map_err(invalid)?;
        let c = &s.criteria;
        self.conn.execute(
            "INSERT INTO saved_searches (name, query, account_id, label_id, unread_only,
                flagged_only, attachments_only, newer_than_days, include_trash, sender,
                recipient, date_from, date_to, min_size, max_size, position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                (SELECT COALESCE(MAX(position), 0) + 1 FROM saved_searches))",
            params![
                name,
                c.query.trim(),
                c.account_id,
                c.label_id,
                c.unread_only,
                c.flagged_only,
                c.attachments_only,
                c.newer_than_days,
                c.include_trash,
                c.sender.trim(),
                c.recipient.trim(),
                c.date_from,
                c.date_to,
                c.min_size,
                c.max_size
            ],
        )?;
        self.saved_search(self.conn.last_insert_rowid())
    }

    pub fn update_saved_search(&self, id: i64, s: &NewSavedSearch) -> Result<SavedSearch> {
        let name = s.validate().map_err(invalid)?;
        let c = &s.criteria;
        let n = self.conn.execute(
            "UPDATE saved_searches SET name = ?2, query = ?3, account_id = ?4, label_id = ?5,
                unread_only = ?6, flagged_only = ?7, attachments_only = ?8,
                newer_than_days = ?9, include_trash = ?10, sender = ?11, recipient = ?12,
                date_from = ?13, date_to = ?14, min_size = ?15, max_size = ?16
             WHERE id = ?1",
            params![
                id,
                name,
                c.query.trim(),
                c.account_id,
                c.label_id,
                c.unread_only,
                c.flagged_only,
                c.attachments_only,
                c.newer_than_days,
                c.include_trash,
                c.sender.trim(),
                c.recipient.trim(),
                c.date_from,
                c.date_to,
                c.min_size,
                c.max_size
            ],
        )?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        self.saved_search(id)
    }

    pub fn delete_saved_search(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM saved_searches WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Messages that match the criteria, from newest to oldest.
    pub fn find_messages(&self, c: &SearchCriteria, limit: i64) -> Result<Vec<MessageSummary>> {
        self.matching(c, "m.date DESC, m.id DESC", limit)
    }

    /// Like [`Self::find_messages`], but if there is free text the best matches go first.
    pub fn search_with(&self, c: &SearchCriteria, limit: i64) -> Result<Vec<MessageSummary>> {
        c.validate().map_err(invalid)?;
        if to_fts_query(&c.query).is_empty() {
            return self.find_messages(c, limit);
        }
        self.matching(c, "bm25(messages_fts), m.date DESC", limit)
    }

    fn matching(&self, c: &SearchCriteria, order: &str, limit: i64) -> Result<Vec<MessageSummary>> {
        let (sql, mut p) = criteria_sql(c, MESSAGE_SELECT);
        p.push(Box::new(limit));
        let mut st = self.conn.prepare(&format!("{sql} ORDER BY {order} LIMIT ?"))?;
        let rows: Vec<_> = st
            .query_map(params_from_iter(p.iter()), row_to_summary)?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|s| self.with_addresses(s?)).collect()
    }

    /// Unread messages that match the criteria (for the sidebar counter).
    pub fn count_unread(&self, c: &SearchCriteria) -> Result<i64> {
        let c = SearchCriteria { unread_only: true, ..c.clone() };
        let (sql, p) = criteria_sql(&c, "SELECT COUNT(*) FROM messages m");
        Ok(self.conn.query_row(&sql, params_from_iter(p.iter()), |r| r.get(0))?)
    }

    /// Messages with a label (in all accounts).
    pub fn messages_with_label(&self, label_id: i64, limit: i64) -> Result<Vec<MessageSummary>> {
        let c = SearchCriteria { label_id: Some(label_id), ..Default::default() };
        self.find_messages(&c, limit)
    }
}

/// Start of a local day, as dates are stored.
fn day_start(day: NaiveDate) -> String {
    let midnight = day.and_time(NaiveTime::MIN);
    // Where the clocks change at midnight, that time may not exist.
    let utc = match midnight.and_local_timezone(Local).earliest() {
        Some(t) => t.to_utc(),
        None => midnight.and_utc(),
    };
    utc.to_rfc3339()
}

/// SQL with the criteria appended to `select`, and its parameters in order.
fn criteria_sql(c: &SearchCriteria, select: &str) -> (String, Vec<Box<dyn ToSql>>) {
    let mut sql = format!("{select} JOIN folders f ON f.id = m.folder_id");
    let mut p: Vec<Box<dyn ToSql>> = Vec::new();
    let fts = [
        to_fts_query(&c.query),
        fts_terms("sender", &c.sender),
        fts_terms("recipients", &c.recipient),
    ]
    .join(" ");
    if fts.trim().is_empty() {
        sql += " WHERE 1";
    } else {
        sql += " JOIN messages_fts ON messages_fts.rowid = m.id WHERE messages_fts MATCH ?";
        p.push(Box::new(fts));
    }
    let mut with = |condition: &str, value: Option<Box<dyn ToSql>>| {
        if let Some(v) = value {
            sql += " AND ";
            sql += condition;
            p.push(v);
        }
    };
    fn boxed<T: ToSql + 'static>(v: Option<T>) -> Option<Box<dyn ToSql>> {
        v.map(|v| Box::new(v) as _)
    }
    let since = c
        .newer_than_days
        .and_then(|d| Utc::now().checked_sub_signed(chrono::Duration::days(i64::from(d))))
        .map(|d| d.to_rfc3339());
    with("f.account_id = ?", boxed(c.account_id));
    with(
        "EXISTS (SELECT 1 FROM message_keywords k JOIN labels l ON l.keyword = k.keyword
            WHERE k.message_id = m.id AND l.id = ?)",
        boxed(c.label_id),
    );
    with("m.date >= ?", boxed(since));
    with("m.date >= ?", boxed(c.date_from.map(day_start)));
    with("m.date < ?", boxed(c.date_to.and_then(|d| d.succ_opt()).map(day_start)));
    with("m.size >= ?", boxed(c.min_size));
    with("m.size <= ?", boxed(c.max_size));
    for (on, condition) in [
        (c.unread_only, "m.seen = 0"),
        (c.flagged_only, "m.flagged = 1"),
        (
            c.attachments_only,
            "EXISTS (SELECT 1 FROM attachments a
                WHERE a.message_id = m.id AND a.content_id IS NULL)",
        ),
        (!c.include_trash, "(f.role IS NULL OR f.role NOT IN ('trash', 'junk'))"),
    ] {
        if on {
            sql += " AND ";
            sql += condition;
        }
    }
    (sql, p)
}
