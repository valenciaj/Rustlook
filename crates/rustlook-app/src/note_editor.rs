// SPDX-License-Identifier: GPL-3.0-or-later
//! A note, open to write on it. There is no save button: it is saved while typing and on
//! closing.

use crate::notes_view::{ICON, paper_class, show_papers};
use adw::prelude::*;
use gtk::glib;
use rustlook_core::{NOTE_COLORS, NewNote, Note, NoteGroup};
use rustlook_i18n::tr;
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Time without typing before saving.
const SAVE_AFTER: Duration = Duration::from_millis(800);

struct Editor {
    service: Arc<Service>,
    /// The note as it was when opened (`None`: a new one).
    original: Option<Note>,
    /// `None` until there is something to save.
    id: Cell<Option<i64>>,
    groups: Vec<NoteGroup>,
    title: gtk::Entry,
    body: gtk::TextBuffer,
    pin: gtk::ToggleButton,
    group: gtk::DropDown,
    color: RefCell<String>,
    paper: adw::ToolbarView,
    error: gtk::Label,
    timer: Cell<Option<glib::SourceId>>,
}

impl Editor {
    fn content(&self) -> NewNote {
        let (start, end) = self.body.bounds();
        NewNote {
            title: self.title.text().trim().to_string(),
            body: self.body.text(&start, &end, false).to_string(),
            color: self.color.borrow().clone(),
            // The first entry is "No group".
            group_id: (self.group.selected() as usize)
                .checked_sub(1)
                .and_then(|i| self.groups.get(i))
                .map(|g| g.id),
            pinned: self.pin.is_active(),
        }
    }

    /// Saves what is written. An empty note is not saved.
    fn save(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        let note = self.content();
        if note.is_empty() {
            return;
        }
        let res = match self.id.get() {
            Some(id) => self.service.store().update_note(id, &note).map_err(Into::into),
            None => self.service.add_note(note),
        };
        match res {
            Ok(n) => {
                self.id.set(Some(n.id));
                self.error.set_visible(false);
            }
            Err(e) => {
                self.error.set_label(&e.to_string());
                self.error.set_visible(true);
            }
        }
    }

    fn save_soon(self: &Rc<Self>) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        let e = Rc::downgrade(self);
        self.timer.set(Some(glib::timeout_add_local_once(SAVE_AFTER, move || {
            if let Some(e) = e.upgrade() {
                // It has already run: there is nothing to cancel.
                e.timer.take();
                e.save();
            }
        })));
    }

    fn paint(&self, color: &str) {
        self.paper.remove_css_class(&paper_class(&self.color.borrow()));
        self.paper.add_css_class(&paper_class(color));
        self.color.replace(color.to_string());
    }

    /// Deletes the note. Returns it if it already existed when opened, to be able to undo.
    fn delete(&self) -> Option<Note> {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        let id = self.id.take()?;
        if let Err(e) = self.service.store().delete_note(id) {
            tracing::warn!(note = id, "could not delete the note: {e}");
            return None;
        }
        self.original.clone()
    }
}

/// Row of paper colours to choose from. `color` is offered too if it is another one.
pub fn color_row(color: &str, on_choose: impl Fn(&str) + 'static) -> gtk::Box {
    let row = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
    let on_choose = Rc::new(on_choose);
    let mut colors: Vec<(&str, &str)> = NOTE_COLORS.map(|(n, c)| (tr(n), c)).to_vec();
    if !colors.iter().any(|c| c.1.eq_ignore_ascii_case(color)) {
        colors.push((tr("Other"), color));
    }
    show_papers(colors.iter().map(|c| c.1));
    let mut first: Option<gtk::ToggleButton> = None;
    for (name, c) in colors {
        let button = gtk::ToggleButton::builder()
            .css_classes(["note-color", &paper_class(c)])
            .tooltip_text(name)
            .active(c.eq_ignore_ascii_case(color))
            .build();
        button.update_property(&[gtk::accessible::Property::Label(name)]);
        match &first {
            Some(f) => button.set_group(Some(f)),
            None => first = Some(button.clone()),
        }
        let (f, c) = (on_choose.clone(), c.to_string());
        button.connect_toggled(move |b| {
            if b.is_active() {
                f(&c);
            }
        });
        row.append(&button);
    }
    row
}

/// Opens a note, or a new one in the group `group_id`. When it closes, `on_done` gets the note
/// if it was deleted.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    existing: Option<Note>,
    group_id: Option<i64>,
    on_done: impl Fn(Option<Note>) + 'static,
) {
    let start = existing.as_ref().map(|n| n.note.clone()).unwrap_or_else(|| NewNote {
        color: service.settings().notes.color,
        group_id,
        ..Default::default()
    });
    let groups = service.store().note_groups().unwrap_or_default();

    let title = gtk::Entry::builder()
        .placeholder_text(tr("Title"))
        .text(&start.title)
        .max_length(rustlook_core::MAX_NOTE_TITLE as i32)
        .has_frame(false)
        .css_classes(["title-3"])
        .build();
    let body = gtk::TextBuffer::new(None);
    body.set_enable_undo(true);
    body.begin_irreversible_action();
    body.set_text(&start.body);
    body.end_irreversible_action();
    let text = gtk::TextView::builder()
        .buffer(&body)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(2)
        .right_margin(2)
        .vexpand(true)
        .build();
    text.update_property(&[gtk::accessible::Property::Label(tr("Text of the note"))]);
    let pin = gtk::ToggleButton::builder()
        .icon_name("view-pin-symbolic")
        .tooltip_text(tr("Pin: goes first"))
        .active(start.pinned)
        .build();
    let delete = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(tr("Delete note"))
        .build();
    let header = adw::HeaderBar::builder().title_widget(&gtk::Label::new(None)).build();
    header.pack_start(&pin);
    header.pack_start(&delete);

    let mut names = vec![tr("No group")];
    names.extend(groups.iter().map(|g| g.name.as_str()));
    let selected = groups.iter().position(|g| Some(g.id) == start.group_id).map_or(0, |i| i + 1);
    let group = gtk::DropDown::builder()
        .model(&gtk::StringList::new(&names))
        .selected(selected as u32)
        .tooltip_text(tr("Group"))
        .visible(!groups.is_empty())
        .hexpand(true)
        .halign(gtk::Align::End)
        .build();
    let error =
        gtk::Label::builder().wrap(true).xalign(0.0).visible(false).css_classes(["error"]).build();

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(18)
        .margin_end(18)
        .margin_bottom(18)
        .build();
    content.append(&title);
    content.append(&gtk::ScrolledWindow::builder().child(&text).vexpand(true).build());
    content.append(&error);
    let paper = adw::ToolbarView::builder().css_classes(["note-paper"]).content(&content).build();
    paper.add_top_bar(&header);

    let editor = Rc::new(Editor {
        service: service.clone(),
        id: Cell::new(existing.as_ref().map(|n| n.id)),
        original: existing,
        groups,
        title: title.clone(),
        body: body.clone(),
        pin: pin.clone(),
        group: group.clone(),
        color: RefCell::new(start.color.clone()),
        paper: paper.clone(),
        error,
        timer: Cell::new(None),
    });
    show_papers([start.color.as_str()]);
    editor.paint(&start.color);

    // The widgets only hold weak references: the dialog keeps the editor until it closes.
    let changed = {
        let e = Rc::downgrade(&editor);
        move || {
            if let Some(e) = e.upgrade() {
                e.save_soon();
            }
        }
    };
    let colors = {
        let (e, changed) = (Rc::downgrade(&editor), changed.clone());
        color_row(&start.color, move |c| {
            if let Some(e) = e.upgrade() {
                e.paint(c);
                changed();
            }
        })
    };
    let bottom = gtk::Box::builder().spacing(12).build();
    bottom.append(&colors);
    bottom.append(&group);
    content.append(&bottom);
    {
        let c = changed.clone();
        title.connect_changed(move |_| c());
    }
    {
        let c = changed.clone();
        body.connect_changed(move |_| c());
    }
    {
        let c = changed.clone();
        pin.connect_toggled(move |_| c());
    }
    group.connect_selected_notify(move |_| changed());
    {
        let text = text.downgrade();
        title.connect_activate(move |_| {
            if let Some(t) = text.upgrade() {
                t.grab_focus();
            }
        });
    }

    let dialog = adw::Dialog::builder()
        .title(tr("Note"))
        .content_width(440)
        .content_height(460)
        .child(&paper)
        .build();
    let deleted: Rc<Cell<bool>> = Rc::default();
    {
        let (d, deleted) = (dialog.downgrade(), deleted.clone());
        delete.connect_clicked(move |_| {
            deleted.set(true);
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
    }
    let editor = RefCell::new(Some(editor));
    dialog.connect_closed(move |_| {
        let Some(e) = editor.take() else { return };
        // Without any text left, the note goes too.
        let gone = if deleted.get() || e.content().is_empty() {
            e.delete()
        } else {
            e.save();
            None
        };
        on_done(gone);
    });
    dialog.present(Some(parent));
    text.grab_focus();
}

/// Icon and text for when there is nothing to show.
pub fn placeholder(searching: bool) -> adw::StatusPage {
    let (icon, title, description) = if searching {
        ("system-search-symbolic", tr("No notes found"), tr("Try other words."))
    } else {
        (ICON, tr("No notes"), tr("Press + to write the first one."))
    };
    adw::StatusPage::builder().icon_name(icon).title(title).description(description).build()
}
