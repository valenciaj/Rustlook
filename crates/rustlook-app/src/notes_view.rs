// SPDX-License-Identifier: GPL-3.0-or-later
//! Notes view: a board with one section per group and the notes as coloured squares of paper.
//! A note is moved to another group by dragging it there.

use crate::icons::{self, RowIcon};
use crate::note_editor;
use crate::palette;
use crate::shortcuts::{self, Command};
use adw::prelude::*;
use gtk::{gdk, glib};
use rustlook_core::{NewNoteGroup, Note, NoteGroup, needs_dark_text};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use rustlook_store::NoteFilter;
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;
use std::rc::{Rc, Weak};
use std::sync::Arc;

pub const ICON: &str = "accessories-text-editor-symbolic";
/// Side of a note, in pixels.
const SIDE: i32 = 190;
/// Characters of the text that are given to a note on the board: more would not fit.
const PREVIEW: usize = 400;

/// CSS class of a colour (`#rrggbb`, already validated).
pub fn paper_class(color: &str) -> String {
    format!("note-{}", color.trim_start_matches('#').to_ascii_lowercase())
}

fn css(colors: &BTreeSet<String>) -> String {
    let mut css = String::from(
        ".note-card { border-radius: 2px 2px 12px 2px; padding: 12px; \
           box-shadow: 0 1px 2px rgba(0,0,0,.25), 0 4px 8px rgba(0,0,0,.18); }\n\
         .note-board flowboxchild { padding: 6px; border-radius: 8px; }\n\
         .note-board flowboxchild:hover .note-card { filter: brightness(1.04); }\n\
         .note-section { border-radius: 12px; padding: 6px; }\n\
         .note-section:drop(active) { box-shadow: inset 0 0 0 2px @accent_color; }\n\
         .note-paper entry, .note-paper textview, .note-paper textview text { \
           background: none; color: inherit; caret-color: currentColor; }\n\
         .note-paper entry { padding: 0 2px; box-shadow: none; outline: none; }\n\
         button.note-color { min-width: 22px; min-height: 22px; padding: 0; \
           border-radius: 11px; box-shadow: inset 0 0 0 1px rgba(0,0,0,.3); }\n\
         button.note-color:checked { box-shadow: inset 0 0 0 3px rgba(0,0,0,.6); }\n",
    );
    for color in colors {
        let class = paper_class(color);
        let ink = if needs_dark_text(color) { "rgba(0,0,0,.85)" } else { "#ffffff" };
        // The strip on top is where the glue would be.
        css.push_str(&format!(
            ".note-card.{class} {{ color: {ink}; background: linear-gradient(to bottom, \
               shade({color}, 0.93) 0, shade({color}, 0.93) 22px, {color} 26px); }}\n\
             .note-paper.{class} {{ color: {ink}; background: {color}; }}\n\
             button.note-color.{class} {{ background: {color}; }}\n"
        ));
    }
    css
}

/// Loads the style of notes with these colours.
pub fn show_papers<'a>(colors: impl IntoIterator<Item = &'a str>) {
    thread_local! {
        static PROVIDER: OnceCell<gtk::CssProvider> = const { OnceCell::new() };
        static LOADED: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
    }
    let mut loaded = LOADED.with(|l| l.borrow().clone());
    let before = loaded.len();
    let valid = colors.into_iter().filter(|c| rustlook_core::valid_color(c));
    loaded.extend(valid.map(str::to_ascii_lowercase));
    if loaded.len() == before {
        return;
    }
    PROVIDER.with(|p| {
        let provider = p.get_or_init(|| {
            let provider = gtk::CssProvider::new();
            if let Some(display) = gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            provider
        });
        provider.load_from_string(&css(&loaded));
    });
    LOADED.with(|l| l.replace(loaded));
}

struct NotesView {
    service: Arc<Service>,
    board: gtk::Box,
    title: adw::WindowTitle,
    search: gtk::SearchEntry,
    toasts: adw::ToastOverlay,
}

impl NotesView {
    fn refresh(self: &Rc<Self>) {
        while let Some(child) = self.board.first_child() {
            self.board.remove(&child);
        }
        let query = self.search.text().trim().to_string();
        let searching = !query.is_empty();
        let notes = match self.service.notes(&NoteFilter { query, group_id: None }) {
            Ok(notes) => notes,
            Err(e) => return self.toast(&e.to_string()),
        };
        self.title.set_subtitle(&match notes.len() {
            0 => String::new(),
            1 => tr("1 note").to_string(),
            n => trf!("{n} notes", n = n),
        });
        let groups = self.service.store().note_groups().unwrap_or_default();
        if notes.is_empty() && (searching || groups.is_empty()) {
            let page = note_editor::placeholder(searching);
            page.set_vexpand(true);
            self.board.append(&page);
            return;
        }
        show_papers(notes.iter().map(|n| n.note.color.as_str()));
        let of = |id: Option<i64>| -> Vec<Note> {
            notes.iter().filter(|n| n.note.group_id == id).cloned().collect()
        };
        // Empty groups are shown to be able to drop notes in them, but not in a search.
        for g in &groups {
            let inside = of(Some(g.id));
            if !(searching && inside.is_empty()) {
                self.board.append(&section(self, Some(g), inside));
            }
        }
        let loose = of(None);
        if !(searching && loose.is_empty()) {
            // Without groups there is no need for a heading.
            self.board.append(&if groups.is_empty() {
                cards(self, loose).upcast()
            } else {
                section(self, None, loose)
            });
        }
    }

    fn toast(&self, text: &str) {
        // Names of groups are not markup.
        self.toasts.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
    }

    fn open(self: &Rc<Self>, note: Option<Note>, group_id: Option<i64>) {
        let v = self.clone();
        note_editor::present(&self.toasts, &self.service, note, group_id, move |deleted| {
            v.refresh();
            if let Some(note) = deleted {
                v.offer_undo(note);
            }
        });
    }

    fn offer_undo(self: &Rc<Self>, note: Note) {
        let toast =
            adw::Toast::builder().title(tr("Note deleted")).button_label(tr("Undo")).build();
        let v = self.clone();
        toast.connect_button_clicked(move |_| {
            if let Err(e) = v.service.store().restore_note(&note) {
                v.toast(&e.to_string());
            }
            v.refresh();
        });
        self.toasts.add_toast(toast);
    }

    /// Asks for the name of a new group or of an existing one.
    fn edit_group(self: &Rc<Self>, group: Option<&NoteGroup>) {
        let name = adw::EntryRow::builder()
            .title(tr("Name"))
            .text(group.map_or("", |g| &g.name))
            .activates_default(true)
            .build()
            .with_icon("document-edit-symbolic");
        let list = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        list.append(&name);
        let (heading, accept) = match group {
            Some(_) => (tr("Rename group"), tr("Rename")),
            None => (tr("New group"), tr("Create")),
        };
        let alert = adw::AlertDialog::builder().heading(heading).extra_child(&list).build();
        alert.add_responses(&[("cancel", tr("Cancel")), ("ok", accept)]);
        alert.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some("ok"));
        alert.set_close_response("cancel");
        alert.set_response_enabled("ok", group.is_some());
        let weak = alert.downgrade();
        name.connect_changed(move |n| {
            if let Some(a) = weak.upgrade() {
                a.set_response_enabled("ok", !n.text().trim().is_empty());
            }
        });
        let (v, id, entry) = (self.clone(), group.map(|g| g.id), name.clone());
        alert.connect_response(Some("ok"), move |_, _| {
            let new = NewNoteGroup { name: entry.text().to_string() };
            let res = match id {
                Some(id) => v.service.store().rename_note_group(id, &new),
                None => v.service.store().add_note_group(&new),
            };
            match res {
                Ok(_) => v.refresh(),
                Err(e) => v.toast(&e.to_string()),
            }
        });
        alert.present(Some(&self.toasts));
        name.grab_focus();
    }

    /// Asks before deleting only if there are notes in the group.
    fn delete_group(self: &Rc<Self>, group: &NoteGroup, notes: usize) {
        let (v, id) = (self.clone(), group.id);
        let run = move || {
            if let Err(e) = v.service.store().delete_note_group(id) {
                v.toast(&e.to_string());
            }
            v.refresh();
        };
        if notes == 0 {
            return run();
        }
        let alert = adw::AlertDialog::new(
            Some(&trf!("Delete the group {}?", group.name)),
            Some(tr("Its notes are not deleted: they stay in no group.")),
        );
        alert.add_responses(&[("cancel", tr("Cancel")), ("ok", tr("Delete group"))]);
        alert.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        alert.connect_response(Some("ok"), move |_, _| run());
        alert.present(Some(&self.toasts));
    }
}

/// Square of paper with the beginning of the note.
fn card(n: &Note) -> gtk::Widget {
    let note = &n.note;
    let paper = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    let top = gtk::Box::builder().spacing(6).build();
    if !note.title.is_empty() {
        top.append(
            &gtk::Label::builder()
                .label(&note.title)
                .css_classes(["heading"])
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .lines(2)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
    }
    if note.pinned {
        top.append(
            &gtk::Image::builder()
                .icon_name("view-pin-symbolic")
                .tooltip_text(tr("Pinned"))
                .halign(gtk::Align::End)
                .valign(gtk::Align::Start)
                .hexpand(note.title.is_empty())
                .build(),
        );
    }
    if top.first_child().is_some() {
        paper.append(&top);
    }
    if !note.body.trim().is_empty() {
        // The limit of lines is per paragraph: with line separators there is only one.
        let text: String = note
            .body
            .trim()
            .chars()
            .take(PREVIEW)
            .map(|c| if c == '\n' { '\u{2028}' } else { c })
            .collect();
        paper.append(
            &gtk::Label::builder()
                .label(text)
                .xalign(0.0)
                .yalign(0.0)
                .vexpand(true)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .lines(if note.title.is_empty() { 9 } else { 7 })
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
    }
    // Always square, whatever the text.
    let square = gtk::ScrolledWindow::builder()
        .child(&paper)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::External)
        .css_classes(["note-card", &paper_class(&note.color)])
        .width_request(SIDE)
        .height_request(SIDE)
        .can_target(false)
        .build();
    square.upcast()
}

/// The notes of a section.
fn cards(view: &Rc<NotesView>, notes: Vec<Note>) -> gtk::FlowBox {
    let flow = gtk::FlowBox::builder()
        .css_classes(["note-board"])
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .max_children_per_line(30)
        .build();
    for n in &notes {
        let card = card(n);
        let child = gtk::FlowBoxChild::builder().child(&card).build();
        let name = if n.note.title.is_empty() { &n.note.body } else { &n.note.title };
        child.update_property(&[gtk::accessible::Property::Label(name)]);
        let drag = gtk::DragSource::builder()
            .actions(gdk::DragAction::MOVE)
            .content(&gdk::ContentProvider::for_value(&n.id.to_value()))
            .build();
        let c = card.downgrade();
        drag.connect_drag_begin(move |d, _| {
            if let Some(c) = c.upgrade() {
                d.set_icon(Some(&gtk::WidgetPaintable::new(Some(&c))), SIDE / 2, SIDE / 2);
            }
        });
        child.add_controller(drag);
        flow.insert(&child, -1);
    }
    let v = Rc::downgrade(view);
    flow.connect_child_activated(move |_, child| {
        let note = notes.get(child.index() as usize).cloned();
        if let (Some(v), Some(note)) = (v.upgrade(), note) {
            v.open(Some(note), None);
        }
    });
    flow
}

/// Heading of a group (`None`: notes in no group) with its notes. Takes the notes dropped on it.
fn section(view: &Rc<NotesView>, group: Option<&NoteGroup>, notes: Vec<Note>) -> gtk::Widget {
    let area = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["note-section"])
        .build();
    let head = gtk::Box::builder().spacing(6).margin_start(6).build();
    head.append(
        &gtk::Label::builder()
            .label(group.map_or(tr("No group"), |g| &g.name))
            .css_classes(["title-4"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    head.append(
        &gtk::Label::builder().label(notes.len().to_string()).css_classes(["dim-label"]).build(),
    );
    let id = group.map(|g| g.id);
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(tr("New note in this group"))
        .css_classes(["flat"])
        .build();
    let v: Weak<NotesView> = Rc::downgrade(view);
    add.connect_clicked(move |_| {
        if let Some(v) = v.upgrade() {
            v.open(None, id);
        }
    });
    if let Some(g) = group {
        head.append(&add);
        head.append(&group_menu(view, g, notes.len()));
    }
    area.append(&head);
    if notes.is_empty() {
        area.append(
            &gtk::Label::builder()
                .label(tr("Drag notes here"))
                .css_classes(["dim-label"])
                .xalign(0.0)
                .margin_start(6)
                .margin_top(12)
                .margin_bottom(12)
                .build(),
        );
    } else {
        area.append(&cards(view, notes));
    }

    let drop = gtk::DropTarget::new(i64::static_type(), gdk::DragAction::MOVE);
    let v = Rc::downgrade(view);
    drop.connect_drop(move |_, value, _, _| {
        let (Some(v), Ok(note)) = (v.upgrade(), value.get::<i64>()) else { return false };
        // Once the drag is over: refreshing removes the note being dragged.
        glib::idle_add_local_once(move || {
            if let Err(e) = v.service.store().set_note_group(note, id) {
                v.toast(&e.to_string());
            }
            v.refresh();
        });
        true
    });
    area.add_controller(drop);
    area.upcast()
}

fn group_menu(view: &Rc<NotesView>, group: &NoteGroup, notes: usize) -> gtk::MenuButton {
    let (popover, list) = icons::empty_menu();
    let (v, g) = (Rc::downgrade(view), group.clone());
    let rename = icons::content("document-edit-symbolic", tr("Rename"));
    list.append(&icons::menu_item(&popover, &rename, move |_| {
        if let Some(v) = v.upgrade() {
            v.edit_group(Some(&g));
        }
    }));
    let (v, g) = (Rc::downgrade(view), group.clone());
    let delete = icons::content("user-trash-symbolic", tr("Delete"));
    list.append(&icons::menu_item(&popover, &delete, move |_| {
        if let Some(v) = v.upgrade() {
            v.delete_group(&g, notes);
        }
    }));
    gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(tr("Group options"))
        .css_classes(["flat"])
        .popover(&popover)
        .build()
}

pub fn build(service: &Arc<Service>) -> gtk::Widget {
    let title = adw::WindowTitle::new(tr("Notes"), "");
    let board = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    let search =
        gtk::SearchEntry::builder().placeholder_text(tr("Search notes")).hexpand(true).build();
    let toasts = adw::ToastOverlay::new();
    let view = Rc::new(NotesView {
        service: service.clone(),
        board: board.clone(),
        title: title.clone(),
        search: search.clone(),
        toasts: toasts.clone(),
    });

    let add = gtk::Button::builder().icon_name("list-add-symbolic").build();
    shortcuts::tooltip(&add, tr("New note"), Command::New);
    let new_group = gtk::Button::builder()
        .icon_name("folder-new-symbolic")
        .tooltip_text(tr("New group"))
        .build();
    let find = gtk::ToggleButton::builder().icon_name("system-search-symbolic").build();
    shortcuts::tooltip(&find, tr("Search notes"), Command::Search);
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    header.pack_start(&new_group);
    header.pack_end(&add);
    header.pack_end(&find);
    let bar = gtk::SearchBar::builder()
        .child(&adw::Clamp::builder().maximum_size(480).child(&search).build())
        .build();
    bar.connect_entry(&search);
    find.bind_property("active", &bar, "search-mode-enabled").bidirectional().build();
    {
        let v = Rc::downgrade(&view);
        search.connect_search_changed(move |_| {
            if let Some(v) = v.upgrade() {
                v.refresh();
            }
        });
    }
    {
        let v = view.clone();
        add.connect_clicked(move |_| v.open(None, None));
    }
    {
        let v = view.clone();
        new_group.connect_clicked(move |_| v.edit_group(None));
        palette::offer(&new_group, "folder-new-symbolic", tr("New group"), tr("Notes"), {
            let button = new_group.downgrade();
            move || {
                if let Some(b) = button.upgrade() {
                    b.emit_clicked()
                }
            }
        });
    }

    let content = adw::ToolbarView::new();
    content.add_top_bar(&header);
    content.add_top_bar(&bar);
    content.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .child(&board)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build(),
    ));
    shortcuts::on(&content, move |command| match command {
        Command::New => shortcuts::press(&add),
        Command::Search => {
            bar.set_search_mode(true);
            search.grab_focus()
        }
        _ => false,
    });
    // Also on returning to the view, in case there were changes (API, settings).
    {
        let v = view.clone();
        crate::device_sync::on_change(&toasts, move || v.refresh());
    }
    content.connect_map(move |_| view.refresh());
    toasts.set_child(Some(&content));
    toasts.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_colour_has_its_style() {
        assert_eq!(paper_class("#C0E0FF"), "note-c0e0ff");
        let css = css(&BTreeSet::from(["#c0e0ff".to_string(), "#1c71d8".to_string()]));
        assert!(css.contains(".note-paper.note-c0e0ff { color: rgba(0,0,0,.85)"));
        assert!(css.contains(".note-paper.note-1c71d8 { color: #ffffff"));
    }
}
