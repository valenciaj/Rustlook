// SPDX-License-Identifier: GPL-3.0-or-later
//! Signatures, text blocks and templates.

use crate::{Error, Result, Store};
use rusqlite::{Row, params};
use rustlook_core::{
    AttachmentData, NewTemplate, NewTextBlock, Signature, Template, TextBlock, check_signatures,
};
use rustlook_i18n::tr;

fn invalid(e: rustlook_core::Error) -> Error {
    match e {
        rustlook_core::Error::Invalid(m) | rustlook_core::Error::NotFound(m) => Error::Invalid(m),
    }
}

fn to_json(images: &[AttachmentData]) -> Result<String> {
    serde_json::to_string(images).map_err(|e| Error::Invalid(e.to_string()))
}

fn images(r: &Row, column: usize) -> rusqlite::Result<Vec<AttachmentData>> {
    let json: String = r.get(column)?;
    serde_json::from_str(&json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, e.into())
    })
}

impl Store {
    // ---------- Signatures ----------

    /// Signatures of the account, in the user's order.
    pub fn signatures(&self, account_id: i64) -> Result<Vec<Signature>> {
        self.account(account_id)?;
        let mut st = self.conn.prepare(
            "SELECT name, body, html, images, is_default FROM signatures
             WHERE account_id = ?1 ORDER BY position",
        )?;
        let rows = st.query_map([account_id], |r| {
            Ok(Signature {
                name: r.get(0)?,
                body: r.get(1)?,
                html: r.get(2)?,
                images: images(r, 3)?,
                default: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Replaces all the signatures of the account.
    pub fn set_signatures(&self, account_id: i64, signatures: &[Signature]) -> Result<()> {
        self.account(account_id)?;
        let signatures = check_signatures(signatures).map_err(invalid)?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM signatures WHERE account_id = ?1", [account_id])?;
        for (i, s) in signatures.iter().enumerate() {
            tx.execute(
                "INSERT INTO signatures (account_id, name, body, html, images, is_default, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    account_id,
                    s.name,
                    s.body,
                    s.html,
                    to_json(&s.images)?,
                    s.default,
                    i as i64
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Changes the text of the default signature, without formatting; empty or `None` removes it.
    pub fn set_signature(&self, account_id: i64, signature: Option<&str>) -> Result<()> {
        let mut all = self.signatures(account_id)?;
        let body = signature.map(str::trim_end).filter(|s| !s.trim().is_empty());
        let main = tr("Main");
        let at = all.iter().position(|s| s.default);
        match (body, at) {
            (None, None) => return Ok(()),
            (None, Some(i)) => {
                all.remove(i);
            }
            (Some(body), at) => {
                // One with that name that was not the default becomes it.
                let i = at.or_else(|| all.iter().position(|s| s.name == main));
                let name = i.map_or_else(|| main.to_string(), |i| all[i].name.clone());
                let new =
                    Signature { name, body: body.into(), default: true, ..Default::default() };
                match i {
                    Some(i) => all[i] = new,
                    None => all.insert(0, new),
                }
            }
        }
        self.set_signatures(account_id, &all)
    }

    // ---------- Text blocks ----------

    pub fn text_blocks(&self) -> Result<Vec<TextBlock>> {
        let mut st = self.conn.prepare(
            "SELECT id, name, body, html, images FROM text_blocks ORDER BY name COLLATE NOCASE",
        )?;
        let rows = st.query_map([], |r| {
            Ok(TextBlock {
                id: r.get(0)?,
                content: NewTextBlock {
                    name: r.get(1)?,
                    body: r.get(2)?,
                    html: r.get(3)?,
                    images: images(r, 4)?,
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Creates the block or, if there is already one with that name, replaces it.
    pub fn save_text_block(&self, block: &NewTextBlock) -> Result<TextBlock> {
        let b = block.clone().checked().map_err(invalid)?;
        let id = self.conn.query_row(
            "INSERT INTO text_blocks (name, body, html, images) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (name) DO UPDATE SET body = excluded.body, html = excluded.html,
             images = excluded.images RETURNING id",
            params![b.name, b.body, b.html, to_json(&b.images)?],
            |r| r.get(0),
        )?;
        Ok(TextBlock { id, content: b })
    }

    /// Changes a block, its name included.
    pub fn update_text_block(&self, id: i64, block: &NewTextBlock) -> Result<TextBlock> {
        let b = block.clone().checked().map_err(invalid)?;
        let changed = self
            .conn
            .execute(
                "UPDATE text_blocks SET name = ?2, body = ?3, html = ?4, images = ?5 WHERE id = ?1",
                params![id, b.name, b.body, b.html, to_json(&b.images)?],
            )
            .map_err(|e| match e.sqlite_error_code() {
                Some(rusqlite::ErrorCode::ConstraintViolation) => Error::Conflict(b.name.clone()),
                _ => e.into(),
            })?;
        match changed {
            0 => Err(Error::NotFound),
            _ => Ok(TextBlock { id, content: b }),
        }
    }

    pub fn delete_text_block(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM text_blocks WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    // ---------- Templates ----------

    pub fn templates(&self) -> Result<Vec<Template>> {
        let mut st = self
            .conn
            .prepare("SELECT id, name, subject, body, html, images FROM templates ORDER BY name")?;
        let rows = st.query_map([], |r| {
            Ok(Template {
                id: r.get(0)?,
                content: NewTemplate {
                    name: r.get(1)?,
                    subject: r.get(2)?,
                    body: r.get(3)?,
                    html: r.get(4)?,
                    images: images(r, 5)?,
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Creates the template or, if there is already one with that name, replaces it.
    pub fn save_template(&self, template: &NewTemplate) -> Result<Template> {
        let t = template.clone().checked().map_err(invalid)?;
        let id = self.conn.query_row(
            "INSERT INTO templates (name, subject, body, html, images) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (name) DO UPDATE SET subject = excluded.subject, body = excluded.body,
             html = excluded.html, images = excluded.images RETURNING id",
            params![t.name, t.subject, t.body, t.html, to_json(&t.images)?],
            |r| r.get(0),
        )?;
        Ok(Template { id, content: t })
    }

    pub fn delete_template(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM templates WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }
}
