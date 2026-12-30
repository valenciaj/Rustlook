// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → Notes: settings of the `[notes]` section of config.toml.

use crate::icons::RowIcon;
use crate::notes_view::ICON;
use adw::prelude::*;
use rustlook_core::config::{Config, NoteSort};
use rustlook_i18n::{msg, tr};
use std::cell::RefCell;
use std::rc::Rc;

const SORTS: [(&str, NoteSort); 3] = [
    (msg!("Last changed first"), NoteSort::Changed),
    (msg!("Newest first"), NoteSort::Created),
    (msg!("By title"), NoteSort::Title),
];

pub struct NotePrefs {
    sort: adw::ComboRow,
    color: Rc<RefCell<String>>,
}

impl NotePrefs {
    pub fn build(dialog: &crate::prefs_dialog::PrefsDialog, c: &Config) -> Self {
        let n = &c.notes;
        let page = adw::PreferencesPage::builder()
            .name("notes")
            .title(tr("Notes"))
            .icon_name(ICON)
            .build();
        dialog.add(&page);
        let sort = adw::ComboRow::builder()
            .title(tr("Sort"))
            .subtitle(tr("Pinned notes always go first"))
            .model(&gtk::StringList::new(&SORTS.map(|s| tr(s.0))))
            .selected(SORTS.iter().position(|s| s.1 == n.sort).unwrap_or(0) as u32)
            .build()
            .with_icon("view-sort-ascending-symbolic");
        let color = Rc::new(RefCell::new(n.color.clone()));
        let chosen = color.clone();
        let colors = crate::note_editor::color_row(&n.color, move |c| {
            chosen.replace(c.to_string());
        });
        let color_row = adw::ActionRow::builder()
            .title(tr("Colour of new ones"))
            .build()
            .with_icon("color-select-symbolic");
        color_row.add_suffix(&colors);
        let group = adw::PreferencesGroup::builder()
            .description(tr("Notes stay on this computer, encrypted like the mail."))
            .build();
        group.add(&sort);
        group.add(&color_row);
        page.add(&group);
        Self { sort, color }
    }

    pub fn apply(&self, c: &mut Config) {
        c.notes.sort = SORTS[self.sort.selected() as usize].1;
        c.notes.color = self.color.borrow().clone();
    }
}
