// SPDX-License-Identifier: GPL-3.0-or-later
//! Notes like sticky notes, and the groups they are in.

use crate::{Error, Result, labels::valid_color};
use chrono::{DateTime, Utc};
use rustlook_i18n::{msg, tr, trf};
use serde::{Deserialize, Serialize};

/// Paper colours offered (name, `#rrggbb`). The first one is the default.
pub const NOTE_COLORS: [(&str, &str); 7] = [
    (msg!("Yellow"), "#fff1a1"),
    (msg!("Orange"), "#ffd3a3"),
    (msg!("Pink"), "#ffc7da"),
    (msg!("Purple"), "#e0cffa"),
    (msg!("Blue"), "#c0e0ff"),
    (msg!("Green"), "#cdf0c0"),
    (msg!("White"), "#f6f5f4"),
];

/// Longest title of a note, in characters.
pub const MAX_NOTE_TITLE: usize = 200;

/// Data to create or change a note.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewNote {
    pub title: String,
    pub body: String,
    /// `#rrggbb`. Empty: the configured one for a new note; when changing it, the one it has.
    pub color: String,
    /// `None`: in no group.
    pub group_id: Option<i64>,
    /// Pinned notes go first.
    pub pinned: bool,
}

impl NewNote {
    /// Without any text there is nothing to keep.
    pub fn is_empty(&self) -> bool {
        self.title.trim().is_empty() && self.body.trim().is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        if self.is_empty() {
            return Err(Error::Invalid(tr("the note is empty").into()));
        }
        if self.title.trim().chars().count() > MAX_NOTE_TITLE {
            return Err(Error::Invalid(trf!(
                "the title of a note can have up to {} characters",
                MAX_NOTE_TITLE
            )));
        }
        if !self.color.is_empty() && !valid_color(&self.color) {
            return Err(Error::Invalid(trf!("invalid colour: {} (use #rrggbb)", self.color)));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: i64,
    #[serde(flatten)]
    pub note: NewNote,
    pub created_at: DateTime<Utc>,
    /// Last change of the text.
    pub updated_at: DateTime<Utc>,
}

/// Data to create or rename a group of notes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewNoteGroup {
    pub name: String,
}

impl NewNoteGroup {
    /// Returns the name without surrounding spaces.
    pub fn validate(&self) -> Result<String> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(Error::Invalid(
                tr("the name of a group must have between 1 and 64 characters").into(),
            ));
        }
        Ok(name.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteGroup {
    pub id: i64,
    pub name: String,
}

/// Does black text read better than white on this colour (`#rrggbb`)?
pub fn needs_dark_text(color: &str) -> bool {
    let channel =
        |i: usize| color.get(i..i + 2).and_then(|h| u32::from_str_radix(h, 16).ok()).unwrap_or(255);
    // Perceived brightness (ITU-R BT.601), in thousandths.
    channel(1) * 299 + channel(3) * 587 + channel(5) * 114 > 128_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_needs_some_text() {
        let note = |title: &str, body: &str| NewNote {
            title: title.into(),
            body: body.into(),
            ..Default::default()
        };
        assert!(note(" ", "\n").validate().is_err());
        assert!(note("Compra", "").validate().is_ok());
        assert!(note("", "pan").validate().is_ok());
        assert!(note(&"a".repeat(MAX_NOTE_TITLE + 1), "").validate().is_err());
        assert!(NewNote { color: "red".into(), ..note("a", "") }.validate().is_err());
    }

    #[test]
    fn colours() {
        for (name, color) in NOTE_COLORS {
            assert!(valid_color(color) && needs_dark_text(color), "{name}");
        }
        assert!(!needs_dark_text("#1c71d8") && !needs_dark_text("#000000"));
    }

    #[test]
    fn group_names() {
        let group = |name: &str| NewNoteGroup { name: name.into() }.validate();
        assert_eq!(group(" Casa ").unwrap(), "Casa");
        assert!(group("  ").is_err());
    }
}
