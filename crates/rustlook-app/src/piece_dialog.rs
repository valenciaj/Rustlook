// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialog to write a piece of text with formatting and give it a name: a signature or a block.

use crate::icons::RowIcon;
use crate::rich_editor::{Editor, Piece};
use crate::shortcuts;
use adw::prelude::*;
use rustlook_core::config::ComposeFormat;
use rustlook_i18n::tr;
use rustlook_service::Service;
use std::sync::Arc;

/// Opens the dialog. `save` receives the name and the text; if it fails, the dialog stays open
/// with the error.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    title: &str,
    (name, piece): (&str, &Piece),
    save: impl Fn(String, Piece) -> Result<(), String> + 'static,
) {
    let name = adw::EntryRow::builder()
        .title(tr("Name"))
        .use_markup(false)
        .text(name)
        .build()
        .with_icon("text-editor-symbolic");
    let fields = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    fields.append(&name);
    let view = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .css_classes(["card"])
        .build();
    // The formatting is always kept; each message uses it or not depending on its settings.
    let editor = Editor::attach(&view, ComposeFormat::Auto);
    {
        let service = service.clone();
        editor.on_cell(move |cell| crate::spelling::attach(cell, &service));
    }
    editor.load(&piece.rich.to_plain(), Some(&piece.rich.to_html()), &piece.images);
    crate::spelling::attach(&view, service);
    let error =
        gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["error"]).visible(false).build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&fields);
    content.append(&editor.bar);
    content.append(&gtk::ScrolledWindow::builder().child(&view).vexpand(true).build());
    content.append(&error);

    let ok = gtk::Button::builder().label(tr("Save")).css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::new();
    header.pack_end(&ok);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(680)
        .content_height(440)
        .child(&toolbar)
        .build();
    dialog.set_focus(Some(if name.text().is_empty() {
        name.upcast_ref::<gtk::Widget>()
    } else {
        view.upcast_ref()
    }));
    {
        let (editor, dialog) = (editor.clone(), dialog.downgrade());
        ok.connect_clicked(move |_| {
            let result = if name.text().trim().is_empty() {
                Err(tr("Give it a name").to_string())
            } else {
                save(name.text().trim().into(), editor.piece().trim_end())
            };
            match result {
                Ok(()) => {
                    if let Some(d) = dialog.upgrade() {
                        d.close();
                    }
                }
                Err(e) => {
                    error.set_label(&e);
                    error.set_visible(true);
                }
            }
        });
    }
    shortcuts::on_compose(&dialog, move |command| editor.run(command));
    dialog.present(Some(parent));
}
