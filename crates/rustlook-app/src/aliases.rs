// SPDX-License-Identifier: GPL-3.0-or-later
//! Aliases in the interface: the list in the account dialog and the composer's "From".

use crate::icons::RowIcon;
use adw::prelude::*;
use rustlook_core::{Account, Address, parse_alias};
use rustlook_i18n::tr;
use rustlook_service::Service;
use std::cell::RefCell;
use std::rc::Rc;

/// Editable list of aliases, one row for each.
#[derive(Clone)]
pub struct Editor {
    pub group: adw::PreferencesGroup,
    rows: Rc<RefCell<Vec<adw::EntryRow>>>,
}

impl Editor {
    pub fn new(aliases: &[Address]) -> Self {
        let add = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(tr("Add alias"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let group = adw::PreferencesGroup::builder()
            .title(tr("Aliases"))
            .description(tr(
                "Other addresses you can send from with this account. Your mail server must allow them.",
            ))
            .header_suffix(&add)
            .build();
        let editor = Self { group, rows: Rc::default() };
        for a in aliases {
            editor.add_row(&label(a));
        }
        let (group, rows) = (editor.group.downgrade(), Rc::downgrade(&editor.rows));
        add.connect_clicked(move |_| {
            if let (Some(group), Some(rows)) = (group.upgrade(), rows.upgrade()) {
                Self { group, rows }.add_row("").grab_focus();
            }
        });
        editor
    }

    fn add_row(&self, text: &str) -> adw::EntryRow {
        let row = adw::EntryRow::builder()
            .title(tr("Address, or Name <address>"))
            .use_markup(false)
            .text(text)
            .build()
            .with_icon("mail-send-symbolic");
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Remove alias"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (group, rows, weak) =
            (self.group.downgrade(), Rc::downgrade(&self.rows), row.downgrade());
        remove.connect_clicked(move |_| {
            if let (Some(group), Some(rows), Some(row)) =
                (group.upgrade(), rows.upgrade(), weak.upgrade())
            {
                rows.borrow_mut().retain(|r| r != &row);
                group.remove(&row);
            }
        });
        row.add_suffix(&remove);
        self.group.add(&row);
        self.rows.borrow_mut().push(row.clone());
        row
    }

    /// The aliases as they are in the form, for the account whose main address is `main`.
    /// Empty rows are ignored.
    pub fn read(&self, main: &str) -> rustlook_core::Result<Vec<Address>> {
        let texts = self.rows.borrow().iter().map(|r| r.text().to_string()).collect::<Vec<_>>();
        let aliases = texts
            .iter()
            .filter(|t| !t.trim().is_empty())
            .map(|t| parse_alias(t))
            .collect::<rustlook_core::Result<Vec<_>>>()?;
        rustlook_core::check_aliases(main, &aliases)
    }
}

/// `Name <address>`, or just the address.
pub fn label(a: &Address) -> String {
    match &a.name {
        Some(name) => format!("{name} <{}>", a.email),
        None => a.email.clone(),
    }
}

/// The composer's "From" choices: every address of every account, as (account, address).
pub fn senders(service: &Service, accounts: &[Account]) -> Vec<(i64, Address)> {
    accounts
        .iter()
        .flat_map(|a| {
            let addresses = service.sender_addresses(a.id).unwrap_or_else(|_| vec![a.address()]);
            addresses.into_iter().map(|address| (a.id, address))
        })
        .collect()
}
