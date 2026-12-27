// SPDX-License-Identifier: GPL-3.0-or-later
//! Menus of the composer with saved text: templates (a whole message) and blocks (a piece to
//! insert anywhere).

use crate::icons;
use crate::piece_dialog;
use crate::rich_editor::{Editor, Piece};
use adw::prelude::*;
use rustlook_core::{NewTemplate, NewTextBlock, TextBlock};
use rustlook_i18n::tr;
use rustlook_service::Service;
use std::rc::Rc;
use std::sync::Arc;

fn content_box() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .width_request(280)
        .build()
}

fn empty_label(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).css_classes(["dim-label"]).margin_top(6).build()
}

/// List that is scrolled when it is long.
fn scrolled(list: &gtk::ListBox) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .child(list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(320)
        .build()
}

fn row(icon: &str, name: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.append(&gtk::Image::from_icon_name(icon));
    row.append(
        &gtk::Label::builder()
            .label(name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    row
}

fn row_button(row: &gtk::Box, icon: &str, tooltip: &str, f: impl Fn() + 'static) {
    let b = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .css_classes(["flat", "circular"])
        .build();
    b.connect_clicked(move |_| f());
    row.append(&b);
}

/// Fills the popover of a button each time it opens.
fn button(
    icon: &str,
    tooltip: &str,
    build: impl Fn(&gtk::Popover) -> gtk::Box + 'static,
) -> gtk::MenuButton {
    let popover = gtk::Popover::new();
    popover.connect_show(move |p| p.set_child(Some(&build(p))));
    gtk::MenuButton::builder().icon_name(icon).tooltip_text(tooltip).popover(&popover).build()
}

/// Button with the templates: clicking one inserts it; the message can also be saved as one.
pub fn templates(
    service: &Arc<Service>,
    subject: &adw::EntryRow,
    editor: &Rc<Editor>,
) -> gtk::MenuButton {
    let (service, subject, editor) = (service.clone(), subject.clone(), editor.clone());
    button("insert-text-symbolic", tr("Templates"), move |popover| {
        templates_menu(popover, &service, &subject, &editor)
    })
}

fn templates_menu(
    popover: &gtk::Popover,
    service: &Arc<Service>,
    subject: &adw::EntryRow,
    editor: &Rc<Editor>,
) -> gtk::Box {
    let content = content_box();
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let templates = service.store().templates().unwrap_or_default();
    if templates.is_empty() {
        content.append(&empty_label(tr("No templates yet")));
    }
    for t in &templates {
        let row = row("text-x-generic-symbolic", &t.content.name);
        let (svc, p, id) = (service.clone(), popover.downgrade(), t.id);
        row_button(&row, "user-trash-symbolic", tr("Delete template"), move || {
            let _ = svc.store().delete_template(id);
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
        });
        list.append(&row);
    }
    {
        let (p, subject, editor) = (popover.downgrade(), subject.clone(), editor.clone());
        list.connect_row_activated(move |_, row| {
            let Some(t) = templates.get(row.index() as usize).map(|t| &t.content) else { return };
            if subject.text().is_empty() {
                subject.set_text(&t.subject);
            }
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            editor.insert_active(&Piece::new(&t.body, t.html.as_deref(), &t.images));
        });
    }
    content.append(&scrolled(&list));
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let name = gtk::Entry::builder().placeholder_text(tr("Template name")).build();
    let save = gtk::Button::builder()
        .child(&icons::content("document-save-symbolic", tr("Save this message as a template")))
        .build();
    {
        let (svc, p, subject, editor, name) =
            (service.clone(), popover.downgrade(), subject.clone(), editor.clone(), name.clone());
        save.connect_clicked(move |_| {
            let (body, html, images) = editor.piece_without_signature().trim_end().parts();
            let template = NewTemplate {
                name: name.text().into(),
                subject: subject.text().into(),
                body,
                html,
                images,
            };
            match (svc.store().save_template(&template), p.upgrade()) {
                (Ok(_), Some(p)) => p.popdown(),
                (Ok(_), None) => {}
                (Err(e), _) => name.set_placeholder_text(Some(&e.to_string())),
            }
        });
    }
    content.append(&name);
    content.append(&save);
    content
}

/// Button with the blocks: clicking one inserts it where the cursor is.
pub fn blocks(service: &Arc<Service>, editor: &Rc<Editor>) -> gtk::MenuButton {
    let (service, editor) = (service.clone(), editor.clone());
    button("insert-object-symbolic", tr("Reusable blocks"), move |popover| {
        blocks_menu(popover, &service, &editor)
    })
}

fn blocks_menu(popover: &gtk::Popover, service: &Arc<Service>, editor: &Rc<Editor>) -> gtk::Box {
    let content = content_box();
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let blocks = service.store().text_blocks().unwrap_or_default();
    if blocks.is_empty() {
        content.append(&empty_label(tr("No blocks yet")));
    }
    // Opens the dialog from the composer: the popover is about to close.
    let open: Rc<dyn Fn(Option<TextBlock>, Piece)> = {
        let (svc, p, editor) = (service.clone(), popover.downgrade(), editor.clone());
        Rc::new(move |block, piece| {
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            edit_block(&editor.bar, &svc, block, &piece);
        })
    };
    for b in &blocks {
        let row = row("insert-object-symbolic", &b.content.name);
        let (open, block) = (open.clone(), b.clone());
        row_button(&row, "document-edit-symbolic", tr("Edit block"), move || {
            open(Some(block.clone()), block_piece(&block.content));
        });
        let (svc, p, id) = (service.clone(), popover.downgrade(), b.id);
        row_button(&row, "user-trash-symbolic", tr("Delete block"), move || {
            let _ = svc.store().delete_text_block(id);
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
        });
        list.append(&row);
    }
    {
        let (p, editor) = (popover.downgrade(), editor.clone());
        list.connect_row_activated(move |_, row| {
            let Some(b) = blocks.get(row.index() as usize) else { return };
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            editor.insert_active(&block_piece(&b.content));
        });
    }
    content.append(&scrolled(&list));
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let selected = editor.selection();
    let label =
        if selected.is_some() { tr("Save the selection as a block") } else { tr("New block") };
    let new = gtk::Button::builder().child(&icons::content("list-add-symbolic", label)).build();
    new.connect_clicked(move |_| open(None, selected.clone().unwrap_or_default()));
    content.append(&new);
    content
}

fn block_piece(b: &NewTextBlock) -> Piece {
    Piece::new(&b.body, b.html.as_deref(), &b.images)
}

fn edit_block(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    block: Option<TextBlock>,
    piece: &Piece,
) {
    let title = if block.is_some() { tr("Edit block") } else { tr("New block") };
    let name = block.as_ref().map(|b| b.content.name.clone()).unwrap_or_default();
    let id = block.map(|b| b.id);
    let svc = service.clone();
    piece_dialog::present(parent, service, title, (&name, piece), move |name, piece| {
        let (body, html, images) = piece.parts();
        let new = NewTextBlock { name, body, html, images };
        let store = svc.store();
        match id {
            Some(id) => store.update_text_block(id, &new),
            None => store.save_text_block(&new),
        }
        .map(drop)
        .map_err(|e| e.to_string())
    });
}
