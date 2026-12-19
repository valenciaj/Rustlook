// SPDX-License-Identifier: GPL-3.0-or-later
//! Etiquetas (palabras clave IMAP de cada mensaje) y carpetas virtuales.

use crate::{Error, MESSAGE_SELECT, Result, Store, row_to_summary, to_fts_query};
use rusqlite::{OptionalExtension, Row, params};
use rustlook_core::{
    Label, MessageSummary, NewLabel, NewSavedSearch, SavedSearch, SearchCriteria, keyword_for,
};
use std::collections::{BTreeSet, HashMap};

const LABEL_COLS: &str = "id, name, color, keyword, position";
const SEARCH_COLS: &str = "id, name, query, account_id, label_id, unread_only, flagged_only,
    attachments_only, newer_than_days, include_trash, position";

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
    // ---------- Etiquetas ----------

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

    /// Crea una etiqueta. La palabra clave sale del nombre; si ya la usa otra
    /// etiqueta se le añade un número.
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

    /// Cambia nombre y color. La palabra clave no cambia, para no perder la
    /// etiqueta en los mensajes que ya la tienen.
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

    /// Borra la etiqueta. Las palabras clave quedan en los mensajes (y en el
    /// servidor): si se vuelve a crear con el mismo nombre, reaparece.
    pub fn delete_label(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM labels WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Ids de las etiquetas de un mensaje, en el orden de la lista de etiquetas.
    pub fn message_labels(&self, message_id: i64) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare_cached(
            "SELECT l.id FROM message_keywords k JOIN labels l ON l.keyword = k.keyword
             WHERE k.message_id = ?1 ORDER BY l.position, l.id",
        )?;
        Ok(st.query_map([message_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Palabras clave de un mensaje (en minúsculas).
    pub fn message_keywords(&self, message_id: i64) -> Result<BTreeSet<String>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT keyword FROM message_keywords WHERE message_id = ?1")?;
        let rows = st.query_map([message_id], |r| r.get::<_, String>(0))?;
        rows.map(|k| Ok(k?.to_lowercase())).collect()
    }

    /// Palabras clave de todos los mensajes de una carpeta, por id local.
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

    /// Sustituye las palabras clave de un mensaje.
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

    // ---------- Carpetas virtuales ----------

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
                flagged_only, attachments_only, newer_than_days, include_trash, position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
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
                c.include_trash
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
                newer_than_days = ?9, include_trash = ?10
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
                c.include_trash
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

    /// Mensajes que cumplen los criterios, del más reciente al más antiguo.
    pub fn find_messages(&self, c: &SearchCriteria, limit: i64) -> Result<Vec<MessageSummary>> {
        let (sql, fts, since) = criteria_sql(c, MESSAGE_SELECT);
        let mut st =
            self.conn.prepare(&format!("{sql} ORDER BY m.date DESC, m.id DESC LIMIT ?9"))?;
        let mut p = criteria_params(c, fts, since);
        p.push(Box::new(limit));
        let rows: Vec<_> = st
            .query_map(rusqlite::params_from_iter(p.iter()), row_to_summary)?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|s| self.with_addresses(s?)).collect()
    }

    /// No leídos que cumplen los criterios (para el contador de la barra lateral).
    pub fn count_unread(&self, c: &SearchCriteria) -> Result<i64> {
        let c = SearchCriteria { unread_only: true, ..c.clone() };
        let (sql, fts, since) = criteria_sql(&c, "SELECT COUNT(*) FROM messages m");
        let mut st = self.conn.prepare(&sql)?;
        let p = criteria_params(&c, fts, since);
        Ok(st.query_row(rusqlite::params_from_iter(p.iter()), |r| r.get(0))?)
    }

    /// Mensajes con una etiqueta (en todas las cuentas).
    pub fn messages_with_label(&self, label_id: i64, limit: i64) -> Result<Vec<MessageSummary>> {
        let c = SearchCriteria { label_id: Some(label_id), ..Default::default() };
        self.find_messages(&c, limit)
    }
}

/// Parámetros ?1…?8 de `criteria_sql` (el límite, si lo hay, es ?9).
fn criteria_params(
    c: &SearchCriteria,
    fts: Option<String>,
    since: Option<String>,
) -> Vec<Box<dyn rusqlite::ToSql>> {
    vec![
        Box::new(c.account_id),
        Box::new(c.label_id),
        Box::new(c.unread_only),
        Box::new(c.flagged_only),
        Box::new(c.attachments_only),
        Box::new(since),
        Box::new(c.include_trash),
        Box::new(fts),
    ]
}

/// SQL con los filtros de una carpeta virtual a continuación de `select`.
/// Devuelve también la consulta FTS (`None` si no hay texto) y la fecha mínima.
fn criteria_sql(c: &SearchCriteria, select: &str) -> (String, Option<String>, Option<String>) {
    let fts = Some(to_fts_query(&c.query)).filter(|q| !q.is_empty());
    let since = c
        .newer_than_days
        .map(|d| (chrono::Utc::now() - chrono::Duration::days(i64::from(d))).to_rfc3339());
    let fts_join =
        if fts.is_some() { "JOIN messages_fts ON messages_fts.rowid = m.id" } else { "" };
    let fts_where = if fts.is_some() { "AND messages_fts MATCH ?8" } else { "AND ?8 IS NULL" };
    let sql = format!(
        "{select} JOIN folders f ON f.id = m.folder_id {fts_join}
         WHERE (?1 IS NULL OR f.account_id = ?1)
           AND (?2 IS NULL OR EXISTS (SELECT 1 FROM message_keywords k
                JOIN labels l ON l.keyword = k.keyword WHERE k.message_id = m.id AND l.id = ?2))
           AND (?3 = 0 OR m.seen = 0)
           AND (?4 = 0 OR m.flagged = 1)
           AND (?5 = 0 OR EXISTS (SELECT 1 FROM attachments a
                WHERE a.message_id = m.id AND a.content_id IS NULL))
           AND (?6 IS NULL OR m.date >= ?6)
           AND (?7 = 1 OR f.role IS NULL OR f.role NOT IN ('trash', 'junk'))
           {fts_where}"
    );
    (sql, fts, since)
}
