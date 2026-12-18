// SPDX-License-Identifier: GPL-3.0-or-later
//! Autocompletar destinatarios con los contactos al escribir en Para/CC/CCO.

use adw::prelude::*;
use rustlook_service::Service;
use std::sync::Arc;

/// Lo que se está escribiendo: el texto tras la última coma.
fn last_token(text: &str) -> &str {
    text.rsplit(',').next().unwrap_or("").trim()
}

/// Sustituye el último destinatario por `address` y deja «, » para seguir.
fn replace_last(text: &str, address: &str) -> String {
    let head = match text.rfind(',') {
        Some(i) => format!("{}, ", text[..i].trim_end()),
        None => String::new(),
    };
    format!("{head}{address}, ")
}

/// Añade sugerencias de contactos a una fila de destinatarios.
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
    // Evita volver a sugerir justo después de elegir una dirección.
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
        let contacts = svc
            .store()
            .search_contacts(token, svc.settings().compose.suggestions as usize)
            .unwrap_or_default();
        let mut n = 0;
        for c in contacts {
            for email in &c.contact.emails {
                let full = if c.contact.full_name.is_empty() {
                    email.clone()
                } else {
                    format!("{} <{email}>", c.contact.full_name)
                };
                let label = gtk::Label::builder().label(&full).xalign(0.0).build();
                let item = gtk::ListBoxRow::builder().child(&label).build();
                // La dirección completa va en el nombre del widget.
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
    // Al salir del campo, se cierran las sugerencias.
    let focus = gtk::EventControllerFocus::new();
    let p = popover.clone();
    focus.connect_leave(move |_| {
        let p = p.clone();
        // Dejar que un clic en la lista llegue antes de cerrar.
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
