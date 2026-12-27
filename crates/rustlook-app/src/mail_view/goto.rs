// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving around with the keyboard: to a folder, to the next message, and what the mail view
//! offers in the command palette.

use super::{Action, Entry, MailView, UNIFIED_TITLE, display_name, folder_icon, shortcuts};
use crate::palette::{self, Item};
use crate::shortcuts::Command;
use adw::prelude::*;
use rustlook_core::FolderRole;
use rustlook_i18n::{tr, trf};
use std::rc::Rc;

impl MailView {
    /// Opens the folder with this role: that of the account in use or, for the inbox with several
    /// accounts, the unified one. `false` if there is none.
    pub(super) fn go_to(&self, role: FolderRole) -> bool {
        let unified = self.entries.borrow().contains(&Some(Entry::Unified));
        if role == FolderRole::Inbox && unified {
            return self.show_entry(Entry::Unified);
        }
        // Before `store()`: it uses it too, and would wait for itself.
        let account = self.default_account();
        let folders = self.service.store().folders(account).unwrap_or_default();
        let folder = folders.iter().find(|f| f.role == Some(role));
        folder.is_some_and(|f| self.show_entry(Entry::Folder(f.id)))
    }

    /// Selects a row of the sidebar and leaves the focus on its messages.
    fn show_entry(&self, entry: Entry) -> bool {
        let at = self.entries.borrow().iter().position(|e| *e == Some(entry));
        let Some(row) = at.and_then(|i| self.folders.row_at_index(i as i32)) else { return false };
        if !self.search.text().is_empty() {
            self.search.set_text("");
        }
        if row.is_selected() {
            self.load_messages();
        } else {
            self.folders.select_row(Some(&row));
        }
        match self.messages.row_at_index(0) {
            Some(first) => first.grab_focus(),
            // Not on what had it, which may be the search.
            None => row.grab_focus(),
        };
        true
    }

    /// Opens the message `by` rows further down. Without an open one, the one with the focus: after
    /// archiving or deleting, that is the next one.
    pub(super) fn step_message(&self, by: i32) -> bool {
        if self.selection.active() {
            return false;
        }
        let open = self.current_message.borrow().is_some();
        let selected = self.messages.selected_rows().first().map(|r| r.index());
        let focused = self.messages.focus_child().and_downcast::<gtk::ListBoxRow>();
        let at = match selected.filter(|_| open) {
            Some(i) => i + by,
            None => focused.map_or(0, |r| r.index()),
        };
        // A negative position would be the last row.
        let Some(row) = (at >= 0).then(|| self.messages.row_at_index(at)).flatten() else {
            return false;
        };
        row.grab_focus();
        self.messages.emit_by_name::<()>("row-activated", &[&row]);
        true
    }

    pub(super) fn setup_palette(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        palette::provide(&self.toasts, move || {
            weak.upgrade().map(|v| v.palette_items()).unwrap_or_default()
        });
    }

    /// Every row of the sidebar and, for the open or selected messages, labels and folders.
    fn palette_items(self: &Rc<Self>) -> Vec<Item> {
        let mut items = Vec::new();
        let accounts = self.accounts.borrow().clone();
        let email = |id: i64| {
            let account = accounts.iter().find(|a| a.id == id && accounts.len() > 1);
            account.map(|a| a.email.clone()).unwrap_or_default()
        };
        let entries: Vec<Entry> = self.entries.borrow().iter().flatten().copied().collect();
        for entry in entries {
            let store = self.service.store();
            let (icon, name, place) = match entry {
                Entry::Unified => {
                    ("mail-send-receive-symbolic", tr(UNIFIED_TITLE).into(), String::new())
                }
                Entry::Snoozed => (crate::snooze::ICON, tr("Snoozed").into(), String::new()),
                Entry::Folder(id) => {
                    let Ok(f) = store.folder(id) else { continue };
                    // With one account, "Go to Inbox" is already there.
                    if f.role.is_some() && accounts.len() == 1 {
                        continue;
                    }
                    (folder_icon(&f), display_name(&f), email(f.account_id))
                }
                Entry::Label(id) => {
                    let Ok(l) = store.label(id) else { continue };
                    ("user-bookmarks-symbolic", l.name, tr("Labels").into())
                }
                Entry::Virtual(id) => {
                    let Ok(f) = store.saved_search(id) else { continue };
                    ("folder-saved-search-symbolic", f.name, tr("Virtual folders").into())
                }
            };
            drop(store);
            let weak = Rc::downgrade(self);
            items.push(Item::new(icon, trf!("Go to {name}", name = name), place, move || {
                // From another view too.
                shortcuts::run(Command::ViewMail);
                weak.upgrade().is_some_and(|v| v.show_entry(entry))
            }));
        }
        if self.toasts.is_mapped() {
            self.message_items(&mut items);
        }
        items
    }

    fn message_items(self: &Rc<Self>, items: &mut Vec<Item>) {
        let messages = if self.selection.active() {
            self.selected_messages()
        } else {
            self.current_message.borrow().iter().map(|(m, _)| m.clone()).collect()
        };
        let Some(first) = messages.first() else { return };
        let act = |action: Action| {
            let weak = Rc::downgrade(self);
            move || weak.upgrade().map(|v| v.act(action)).is_some()
        };
        for (n, l) in self.labels.borrow().iter().enumerate() {
            let title = trf!("Add or remove the label {name}", name = l.name);
            let item = Item::new(
                "user-bookmarks-symbolic",
                title,
                String::new(),
                act(Action::ToggleLabel(l.id)),
            );
            let key = u8::try_from(n + 1).map(|n| shortcuts::current(Command::Label(n)));
            items.push(item.with_accel(key.unwrap_or_default()));
        }
        // Messages can only be moved inside their account.
        let account = self.account_of_folder(first.folder_id);
        if messages.iter().any(|m| self.account_of_folder(m.folder_id) != account) {
            return;
        }
        let folders = self.service.store().folders(account).unwrap_or_default();
        for f in folders.iter().filter(|f| f.id != first.folder_id) {
            items.push(Item::new(
                folder_icon(f),
                trf!("Move to {name}", name = display_name(f)),
                String::new(),
                act(Action::Move(f.id)),
            ));
        }
    }
}
