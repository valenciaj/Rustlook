// SPDX-License-Identifier: GPL-3.0-or-later
//! Notes and their groups.

use crate::pim::{conflict, invalid, parse_ts, ts};
use crate::{Error, Result, Store};
use chrono::Utc;
use rusqlite::{OptionalExtension, Row, params};
use rustlook_core::config::NoteSort;
use rustlook_core::{NOTE_COLORS, NewNote, NewNoteGroup, Note, NoteGroup};
use rustlook_i18n::trf;

const NOTE_SELECT: &str =
    "SELECT id, group_id, title, body, color, pinned, created_at, updated_at FROM notes";

fn row_to_note(r: &Row) -> rusqlite::Result<Result<Note>> {
    let (created, updated): (String, String) = (r.get(6)?, r.get(7)?);
    let (created_at, updated_at) = match (parse_ts(created), parse_ts(updated)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Ok(Err(e)),
    };
    Ok(Ok(Note {
        id: r.get(0)?,
        note: NewNote {
            group_id: r.get(1)?,
            title: r.get(2)?,
            body: r.get(3)?,
            color: r.get(4)?,
            pinned: r.get(5)?,
        },
        created_at,
        updated_at,
    }))
}

/// Notes that have every word, or the beginning of it. `None`: nothing to search for.
fn fts_query(input: &str) -> Option<String> {
    let words: Vec<_> = input
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{}\"*", w.replace('"', "")))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// Which notes to list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NoteFilter {
    pub group_id: Option<i64>,
    /// Words of the title or the text. Empty: all of them.
    pub query: String,
}

impl Store {
    pub fn note(&self, id: i64) -> Result<Note> {
        self.conn
            .query_row(&format!("{NOTE_SELECT} WHERE id = ?1"), [id], row_to_note)
            .optional()?
            .ok_or(Error::NotFound)?
    }

    /// Notes in the given order, the pinned ones first.
    pub fn notes(&self, f: &NoteFilter, sort: NoteSort) -> Result<Vec<Note>> {
        let order = match sort {
            NoteSort::Changed => "updated_at DESC",
            NoteSort::Created => "created_at DESC",
            // Untitled notes show their text instead.
            NoteSort::Title => "COALESCE(NULLIF(title, ''), body) COLLATE NOCASE",
        };
        let mut st = self.conn.prepare(&format!(
            "{NOTE_SELECT} WHERE (?1 IS NULL OR group_id = ?1)
               AND (?2 IS NULL OR id IN (SELECT rowid FROM notes_fts WHERE notes_fts MATCH ?2))
             ORDER BY pinned DESC, {order}, id DESC"
        ))?;
        let rows = st.query_map(params![f.group_id, fts_query(&f.query)], row_to_note)?;
        rows.map(|r| r.map_err(Error::from).and_then(|x| x)).collect()
    }

    fn check_note(&self, n: &NewNote) -> Result<()> {
        n.validate().map_err(invalid)?;
        n.group_id.map_or(Ok(()), |g| self.note_group(g).map(|_| ()))
    }

    pub fn add_note(&self, n: &NewNote) -> Result<Note> {
        self.check_note(n)?;
        let color = if n.color.is_empty() { NOTE_COLORS[0].1 } else { &n.color };
        self.conn.execute(
            "INSERT INTO notes (group_id, title, body, color, pinned, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![n.group_id, n.title.trim(), n.body, color, n.pinned, ts(Utc::now())],
        )?;
        self.note(self.conn.last_insert_rowid())
    }

    pub fn update_note(&self, id: i64, n: &NewNote) -> Result<Note> {
        self.check_note(n)?;
        let changed = self.conn.execute(
            "UPDATE notes SET group_id = ?2, title = ?3, body = ?4,
                color = COALESCE(NULLIF(?5, ''), color), pinned = ?6,
                updated_at = CASE WHEN title = ?3 AND body = ?4 THEN updated_at ELSE ?7 END
             WHERE id = ?1",
            params![id, n.group_id, n.title.trim(), n.body, n.color, n.pinned, ts(Utc::now())],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        self.note(id)
    }

    /// Moves a note to a group, or out of them all.
    pub fn set_note_group(&self, id: i64, group_id: Option<i64>) -> Result<Note> {
        let old = self.note(id)?;
        self.update_note(id, &NewNote { group_id, ..old.note })
    }

    pub fn delete_note(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM notes WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Puts back a note just deleted, with its dates. If its group is gone, in none.
    pub fn restore_note(&self, n: &Note) -> Result<Note> {
        self.conn.execute(
            "INSERT INTO notes (group_id, title, body, color, pinned, created_at, updated_at)
             VALUES ((SELECT id FROM note_groups WHERE id = ?1), ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                n.note.group_id,
                n.note.title,
                n.note.body,
                n.note.color,
                n.note.pinned,
                ts(n.created_at),
                ts(n.updated_at)
            ],
        )?;
        self.note(self.conn.last_insert_rowid())
    }

    // ---------- Groups ----------

    /// Groups by name.
    pub fn note_groups(&self) -> Result<Vec<NoteGroup>> {
        let mut st = self.conn.prepare("SELECT id, name FROM note_groups ORDER BY name, id")?;
        let rows = st.query_map([], |r| Ok(NoteGroup { id: r.get(0)?, name: r.get(1)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn note_group(&self, id: i64) -> Result<NoteGroup> {
        self.conn
            .query_row("SELECT id, name FROM note_groups WHERE id = ?1", [id], |r| {
                Ok(NoteGroup { id: r.get(0)?, name: r.get(1)? })
            })
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn add_note_group(&self, g: &NewNoteGroup) -> Result<NoteGroup> {
        let name = g.validate().map_err(invalid)?;
        self.conn
            .execute("INSERT INTO note_groups (name) VALUES (?1)", [&name])
            .map_err(|e| conflict(e, &trf!("group {}", name)))?;
        self.note_group(self.conn.last_insert_rowid())
    }

    pub fn rename_note_group(&self, id: i64, g: &NewNoteGroup) -> Result<NoteGroup> {
        let name = g.validate().map_err(invalid)?;
        self.conn
            .execute("UPDATE note_groups SET name = ?2 WHERE id = ?1", params![id, name])
            .map_err(|e| conflict(e, &trf!("group {}", name)))?;
        self.note_group(id)
    }

    /// Deletes a group. Its notes stay, in no group.
    pub fn delete_note_group(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM note_groups WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(title: &str, body: &str) -> NewNote {
        NewNote { title: title.into(), body: body.into(), ..Default::default() }
    }

    fn titles(s: &Store, query: &str, group_id: Option<i64>, sort: NoteSort) -> Vec<String> {
        let f = NoteFilter { group_id, query: query.into() };
        s.notes(&f, sort).unwrap().into_iter().map(|n| n.note.title).collect()
    }

    #[test]
    fn notes_order_and_search() {
        let s = Store::open_in_memory().unwrap();
        let a = s.add_note(&note("Compra", "pan y café")).unwrap();
        assert_eq!(a.note.color, NOTE_COLORS[0].1);
        s.add_note(&note("Avión", "asiento 12: ventana")).unwrap();
        s.add_note(&NewNote { pinned: true, ..note("Wifi", "clave") }).unwrap();
        assert!(s.add_note(&note(" ", "")).is_err());

        let all = |sort| titles(&s, "", None, sort);
        assert_eq!(all(NoteSort::Changed), ["Wifi", "Avión", "Compra"]);
        assert_eq!(all(NoteSort::Title), ["Wifi", "Avión", "Compra"]);
        s.conn
            .execute("UPDATE notes SET created_at = '2030-01-01T00:00:00Z' WHERE id = ?1", [a.id])
            .unwrap();
        assert_eq!(all(NoteSort::Created), ["Wifi", "Compra", "Avión"]);

        let find = |q| titles(&s, q, None, NoteSort::Changed);
        assert_eq!(find("CAFE"), ["Compra"]);
        assert_eq!(find("avi vent"), ["Avión"]);
        assert_eq!(find("12: \"asiento"), ["Avión"]);
        assert!(find("nada").is_empty());
        // Signs alone do not filter.
        assert_eq!(find("- *").len(), 3);

        // The index follows the changes.
        s.update_note(a.id, &note("Compra", "leche")).unwrap();
        assert!(find("cafe").is_empty());
        assert_eq!(find("leche"), ["Compra"]);
        s.delete_note(a.id).unwrap();
        assert!(find("leche").is_empty());
        assert!(matches!(s.delete_note(a.id), Err(Error::NotFound)));
        assert!(matches!(s.update_note(a.id, &note("x", "")), Err(Error::NotFound)));
    }

    #[test]
    fn only_the_text_changes_the_date() {
        let s = Store::open_in_memory().unwrap();
        let id = s.add_note(&note("Compra", "pan")).unwrap().id;
        let old = "2026-01-01T00:00:00Z";
        s.conn.execute("UPDATE notes SET updated_at = ?1, created_at = ?1", [old]).unwrap();
        let blue = NewNote { color: "#c0e0ff".into(), pinned: true, ..note("Compra", "pan") };
        let n = s.update_note(id, &blue).unwrap();
        assert_eq!((ts(n.updated_at).as_str(), n.note.color.as_str()), (old, "#c0e0ff"));
        // Without a colour it keeps the one it has.
        let n = s.update_note(id, &note("Compra", "pan y leche")).unwrap();
        assert_ne!(ts(n.updated_at), old);
        assert_eq!((ts(n.created_at).as_str(), n.note.color.as_str()), (old, "#c0e0ff"));

        // Undoing the deletion keeps everything but the id.
        s.delete_note(id).unwrap();
        let back = s.restore_note(&n).unwrap();
        assert_eq!(Note { id: n.id, ..back }, n);
    }

    #[test]
    fn note_groups() {
        let s = Store::open_in_memory().unwrap();
        let group = |name: &str| s.add_note_group(&NewNoteGroup { name: name.into() });
        let work = group("Trabajo").unwrap();
        let home = group(" casa ").unwrap();
        assert!(matches!(group("CASA"), Err(Error::Conflict(_))));
        assert_eq!(s.note_groups().unwrap(), [home.clone(), work.clone()]);

        let n = s.add_note(&NewNote { group_id: Some(work.id), ..note("Demo", "") }).unwrap();
        s.add_note(&note("Suelta", "")).unwrap();
        assert_eq!(titles(&s, "", Some(work.id), NoteSort::Changed), ["Demo"]);
        s.set_note_group(n.id, Some(home.id)).unwrap();
        assert_eq!(titles(&s, "", Some(home.id), NoteSort::Changed), ["Demo"]);
        assert!(matches!(s.set_note_group(n.id, Some(99)), Err(Error::NotFound)));

        let taken = NewNoteGroup { name: "Trabajo".into() };
        assert!(matches!(s.rename_note_group(home.id, &taken), Err(Error::Conflict(_))));
        let new = NewNoteGroup { name: "Hogar".into() };
        assert_eq!(s.rename_note_group(home.id, &new).unwrap().name, "Hogar");

        // The notes outlive their group.
        let n = s.note(n.id).unwrap();
        s.delete_note_group(home.id).unwrap();
        assert_eq!(s.note(n.id).unwrap().note.group_id, None);
        s.delete_note(n.id).unwrap();
        assert_eq!(s.restore_note(&n).unwrap().note.group_id, None);
    }
}
