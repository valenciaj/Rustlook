// SPDX-License-Identifier: GPL-3.0-or-later
//! Hilos de conversación: los mensajes enlazados con uno por Message-ID,
//! In-Reply-To y References.

use crate::{Result, Store};
use rusqlite::params;
use rustlook_core::MessageSummary;
use std::collections::HashSet;

/// Tope de mensajes por conversación (evita recorrer listas de correo enormes).
const MAX_THREAD: usize = 500;

impl Store {
    /// Conversación del mensaje `id`, del más antiguo al más reciente. Con
    /// `all_folders`, busca en todas las carpetas de su cuenta; si no, solo en la suya.
    pub fn thread_of(&self, id: i64, all_folders: bool) -> Result<Vec<MessageSummary>> {
        let first = self.message(id)?;
        let account_id: i64 = self.conn.query_row(
            "SELECT account_id FROM folders WHERE id = ?1",
            [first.folder_id],
            |r| r.get(0),
        )?;
        let mut st = self.conn.prepare_cached(
            "SELECT m.id, m.message_id, m.in_reply_to, m.refs FROM messages m
             JOIN folders f ON f.id = m.folder_id
             WHERE f.account_id = ?2 AND (?3 OR m.folder_id = ?4)
               AND (m.message_id = ?1
                    OR m.id IN (SELECT message_id FROM message_refs WHERE ref = ?1))",
        )?;

        let mut ids = vec![id];
        let mut seen_ids: HashSet<i64> = HashSet::from([id]);
        let mut keys: HashSet<String> = HashSet::new();
        let mut pending = Vec::new();
        let mut add_keys =
            |mid: Option<String>, irt: Option<String>, refs: String, pending: &mut Vec<String>| {
                let all =
                    mid.into_iter().chain(irt).chain(refs.split_whitespace().map(str::to_string));
                for k in all.filter(|k| !k.is_empty()) {
                    if keys.insert(k.clone()) {
                        pending.push(k);
                    }
                }
            };
        add_keys(
            first.message_id.clone(),
            first.in_reply_to.clone(),
            first.references.join(" "),
            &mut pending,
        );
        while let Some(key) = pending.pop() {
            if ids.len() >= MAX_THREAD {
                break;
            }
            let rows =
                st.query_map(params![key, account_id, all_folders, first.folder_id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })?;
            for row in rows {
                let (mid, msg_id, irt, refs) = row?;
                if seen_ids.insert(mid) {
                    ids.push(mid);
                    add_keys(msg_id, irt, refs, &mut pending);
                }
            }
        }

        let mut out = ids.into_iter().map(|i| self.message(i)).collect::<Result<Vec<_>>>()?;
        out.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
        Ok(out)
    }
}
