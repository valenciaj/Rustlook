// SPDX-License-Identifier: GPL-3.0-or-later
//! What can be exported from the mail view: the selected messages, a folder or a whole account.

use super::folders::full_name;
use super::{Entry, MailView};
use crate::exporter::{self, Choice};
use adw::prelude::*;
use gtk::gio;
use rustlook_i18n::{tr, trf};
use rustlook_service::export::ExportSource;
use std::rc::Rc;

/// Application action of the main menu.
const EXPORT: &str = "export";

impl MailView {
    pub(super) fn setup_export(self: &Rc<Self>) {
        let Some(app) = gio::Application::default() else { return };
        let action = gio::SimpleAction::new(EXPORT, None);
        let weak = Rc::downgrade(self);
        action.connect_activate(move |_, _| {
            if let Some(v) = weak.upgrade() {
                v.export_dialog(v.current.get());
            }
        });
        app.add_action(&action);
    }

    /// Asks what to export, starting with the entry of the sidebar if it is a folder.
    pub(super) fn export_dialog(self: &Rc<Self>, entry: Option<Entry>) {
        let accounts = self.accounts.borrow().clone();
        let mut choices = Vec::new();
        let mut selected = 0;
        for a in &accounts {
            choices.push(Choice {
                source: ExportSource::Account(a.id),
                name: trf!("All the mail of {account}", account = a.email),
            });
            for f in self.service.store().folders(a.id).unwrap_or_default() {
                if matches!(entry, Some(Entry::Folder(id)) if id == f.id) {
                    selected = choices.len();
                }
                choices.push(Choice {
                    source: ExportSource::Folder { id: f.id, subfolders: true },
                    name: match accounts.len() {
                        1 => full_name(&f),
                        _ => format!("{} › {}", a.email, full_name(&f)),
                    },
                });
            }
        }
        if choices.is_empty() {
            let text = tr("Add an account first (Accounts)");
            self.toasts.add_toast(adw::Toast::new(text));
            return;
        }
        exporter::present(&self.toasts, &self.service, choices, selected);
    }

    /// Exports the messages selected in the list. Returns whether there are any.
    pub(super) fn export_selected(self: &Rc<Self>) -> bool {
        let ids: Vec<i64> = self.selected_messages().iter().map(|m| m.id).collect();
        let name = match ids.len() {
            0 => return false,
            1 => tr("1 selected message").to_string(),
            n => trf!("{n} selected messages", n = n),
        };
        let choice = Choice { source: ExportSource::Messages(ids), name };
        exporter::present(&self.toasts, &self.service, vec![choice], 0);
        true
    }
}
