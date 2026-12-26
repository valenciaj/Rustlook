// SPDX-License-Identifier: GPL-3.0-or-later
//! Autocomplete recipients from the contacts and their groups while typing in To/Cc/Bcc.

use adw::prelude::*;
use rustlook_core::Address;
use rustlook_service::Service;
use std::sync::Arc;

/// What is being typed: the text after the last comma.
fn last_token(text: &str) -> &str {
    text.rsplit(',').next().unwrap_or("").trim()
}

/// Replaces the last recipient with `address` and leaves ", " to continue.
fn replace_last(text: &str, address: &str) -> String {
    let head = match text.rfind(',') {
        Some(i) => format!("{}, ", text[..i].trim_end()),
        None => String::new(),
    };
    format!("{head}{address}, ")
}

/// Adds contact suggestions to a recipients row.
pub fn attach(row: &adw::EntryRow, service: &Arc<Service>) {
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let popover = gtk::Popover::builder()
        .child(&list)
        .autohide(false)
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .halign(gtk::Align::Start)
        .build();
    popover.set_parent(row);
    {
        let p = popover.clone();
        row.connect_destroy(move |_| p.unparent());
    }

    let svc = service.clone();
    let (l, p) = (list.clone(), popover.clone());
    // Avoids suggesting again right after choosing an address.
    let picking = std::rc::Rc::new(std::cell::Cell::new(false));
    let picking2 = picking.clone();
    row.connect_changed(move |r| {
        if picking2.get() {
            return;
        }
        let text = r.text();
        let token = last_token(&text);
        while let Some(child) = l.row_at_index(0) {
            l.remove(&child);
        }
        if token.chars().count() < 2 {
            p.popdown();
            return;
        }
        let limit = svc.settings().compose.suggestions as usize;
        let mut n = 0;
        let typed = token.to_lowercase();
        let groups = svc.store().contact_groups().unwrap_or_default();
        for g in groups.iter().filter(|g| g.group.name.to_lowercase().contains(&typed)).take(limit)
        {
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            content.append(&gtk::Image::from_icon_name("system-users-symbolic"));
            content.append(&gtk::Label::new(Some(&g.group.name)));
            let count = crate::contact_groups::count(g);
            content.append(&gtk::Label::builder().label(count).css_classes(["dim-label"]).build());
            let item = gtk::ListBoxRow::builder().child(&content).build();
            item.set_widget_name(&g.group.name);
            l.append(&item);
            n += 1;
        }
        let contacts = svc.store().search_contacts(token, limit).unwrap_or_default();
        for c in contacts {
            for email in &c.contact.emails {
                let name = Some(c.contact.full_name.clone()).filter(|n| !n.is_empty());
                let full = Address { name, email: email.clone() }.to_string();
                let label = gtk::Label::builder().label(&full).xalign(0.0).build();
                let item = gtk::ListBoxRow::builder().child(&label).build();
                // The full address (or the name of the group) goes in the widget's name.
                item.set_widget_name(&full);
                l.append(&item);
                n += 1;
            }
        }
        if n == 0 {
            p.popdown();
        } else {
            p.popup();
        }
    });

    let (r, p) = (row.clone(), popover.clone());
    list.connect_row_activated(move |_, item| {
        let address = item.widget_name();
        picking.set(true);
        r.set_text(&replace_last(&r.text(), &address));
        picking.set(false);
        r.set_position(-1);
        r.grab_focus_without_selecting();
        p.popdown();
    });
    // On leaving the field, the suggestions close.
    let focus = gtk::EventControllerFocus::new();
    let p = popover.clone();
    focus.connect_leave(move |_| {
        let p = p.clone();
        // Let a click on the list arrive before closing.
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
            p.popdown()
        });
    });
    row.add_controller(focus);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        assert_eq!(last_token("ana@x.es, pe"), "pe");
        assert_eq!(last_token("pe"), "pe");
        assert_eq!(replace_last("ana@x.es, pe", "Pepe <p@x.es>"), "ana@x.es, Pepe <p@x.es>, ");
        assert_eq!(replace_last("pe", "Pepe <p@x.es>"), "Pepe <p@x.es>, ");
    }
}
