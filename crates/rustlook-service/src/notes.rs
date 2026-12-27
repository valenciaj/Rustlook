// SPDX-License-Identifier: GPL-3.0-or-later
//! Notes with the order and the colour of the settings.

use crate::{Result, Service};
use rustlook_core::{NewNote, Note};
use rustlook_store::NoteFilter;

impl Service {
    /// Notes in the configured order.
    pub fn notes(&self, f: &NoteFilter) -> Result<Vec<Note>> {
        let sort = self.settings().notes.sort;
        Ok(self.store().notes(f, sort)?)
    }

    /// Creates a note, with the configured colour if it has none.
    pub fn add_note(&self, mut n: NewNote) -> Result<Note> {
        if n.color.is_empty() {
            n.color = self.settings().notes.color;
        }
        Ok(self.store().add_note(&n)?)
    }
}
