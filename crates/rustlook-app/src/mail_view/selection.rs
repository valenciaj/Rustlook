// SPDX-License-Identifier: GPL-3.0-or-later
//! Several messages selected in the list: how they are chosen and the bar with what can be done
//! with all of them.
//!
//! Selecting a conversation selects all its messages in the list; an expanded row, only its own.

use super::{Action, Entry, MailView};
use crate::overflow::OverflowBar;
use crate::run_bg;
use crate::shortcuts::{self, Command};
use adw::prelude::*;
use gtk::gdk::ModifierType as Mods;
use gtk::glib;
use rustlook_core::{FolderRole, MessageSummary, SearchCriteria, Thread};
use rustlook_i18n::{tr, trf};
use rustlook_service::bulk::{BulkAction, BulkReport};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

/// Key that adds rows one by one.
const ADD: Mods = if cfg!(target_os = "macos") { Mods::META_MASK } else { Mods::CONTROL_MASK };

/// What the list shows; the selection is only kept while it is the same.
type Listed = (Option<Entry>, Option<SearchCriteria>);

pub(super) struct Selection {
    /// The bar is showing: the actions are for the selected messages, not for the open one.
    active: Cell<bool>,
    /// The "Select" button is on: rows have a checkbox and a click selects.
    toggle: gtk::ToggleButton,
    /// Message from which Shift+click selects.
    anchor: Cell<Option<i64>>,
    /// The program is changing the selection: do not react to every step.
    paused: Cell<bool>,
    /// An action is running.
    busy: Cell<bool>,
    /// Handles the clicks that select. Grouped with the drag, which can start with the same press.
    click: gtk::GestureClick,
    /// Selected row that was pressed: it is unselected on release, unless it is dragged.
    pressed: RefCell<Option<gtk::ListBoxRow>>,
    listed: RefCell<Option<Listed>>,
    bar: gtk::Revealer,
    count: gtk::Label,
    buttons: OverflowBar,
    read: gtk::Button,
    star: gtk::Button,
    spam: gtk::Button,
    move_menu: gtk::MenuButton,
    label_menu: gtk::MenuButton,
    snooze_menu: gtk::MenuButton,
}

/// Selected messages, to select them again after the list is rebuilt.
pub(super) struct Kept {
    threads: HashSet<i64>,
    children: HashSet<i64>,
}

/// Row with the keyboard focus: its message and its position.
pub(super) struct Focused(Option<i64>, i32);

impl Selection {
    pub(super) fn new() -> Self {
        let toggle = gtk::ToggleButton::builder().icon_name("selection-mode-symbolic").build();
        shortcuts::tooltip(&toggle, tr("Select messages"), Command::SelectMode);
        let count = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let button = |icon: &str| gtk::Button::builder().icon_name(icon).build();
        let buttons = OverflowBar::default();
        buttons.set_halign(gtk::Align::Center);
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .css_classes(["toolbar"])
            .build();
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        top.set_margin_start(6);
        top.append(&count);
        content.append(&top);
        content.append(&buttons);
        let bar = gtk::Revealer::builder()
            .child(&content)
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .build();
        Self {
            active: Cell::new(false),
            toggle,
            anchor: Cell::new(None),
            paused: Cell::new(false),
            busy: Cell::new(false),
            click: gtk::GestureClick::builder()
                .button(gtk::gdk::BUTTON_PRIMARY)
                .propagation_phase(gtk::PropagationPhase::Capture)
                .build(),
            pressed: RefCell::default(),
            listed: RefCell::default(),
            bar,
            count,
            buttons,
            read: button("mail-read-symbolic"),
            star: button("starred-symbolic"),
            spam: button("mail-mark-junk-symbolic"),
            move_menu: gtk::MenuButton::builder()
                .icon_name("folder-symbolic")
                .direction(gtk::ArrowType::Up)
                .build(),
            label_menu: gtk::MenuButton::builder()
                .icon_name("user-bookmarks-symbolic")
                .direction(gtk::ArrowType::Up)
                .tooltip_text(tr("Labels"))
                .build(),
            snooze_menu: gtk::MenuButton::builder()
                .icon_name(crate::snooze::ICON)
                .direction(gtk::ArrowType::Up)
                .build(),
        }
    }

    pub(super) fn toggle(&self) -> &gtk::ToggleButton {
        &self.toggle
    }

    pub(super) fn snooze_menu(&self) -> &gtk::MenuButton {
        &self.snooze_menu
    }

    pub(super) fn move_menu(&self) -> &gtk::MenuButton {
        &self.move_menu
    }

    pub(super) fn label_menu(&self) -> &gtk::MenuButton {
        &self.label_menu
    }

    pub(super) fn bar(&self) -> &gtk::Revealer {
        &self.bar
    }

    pub(super) fn active(&self) -> bool {
        self.active.get()
    }

    /// An action on several messages is running.
    pub(super) fn busy(&self) -> bool {
        self.busy.get()
    }

    pub(super) fn click(&self) -> &gtk::GestureClick {
        &self.click
    }

    /// What was pressed is being dragged, so the release no longer unselects it.
    pub(super) fn forget_press(&self) {
        self.pressed.take();
    }

    /// Adds the checkbox to a new row, hidden until it is needed.
    pub(super) fn add_check(&self, row: &gtk::ListBoxRow) {
        let Some(place) = check_place(row) else { return };
        let check = gtk::CheckButton::builder()
            .can_target(false)
            .can_focus(false)
            .visible(self.toggle.is_active())
            .build();
        place.prepend(&check);
    }
}

fn is_child(row: &gtk::ListBoxRow) -> bool {
    row.has_css_class("thread-child")
}

/// Box of the row where the checkbox goes, as its first child.
fn check_place(row: &gtk::ListBoxRow) -> Option<gtk::Box> {
    let place = if is_child(row) {
        row.child()?
    } else {
        crate::thread_view::row_text(row)?.first_child()?
    };
    place.downcast().ok()
}

/// Messages of a row: those of its conversation in the list or, if it is an expanded one, its own.
fn row_messages<'a>(
    row: &gtk::ListBoxRow,
    messages: &'a [MessageSummary],
    threads: &'a [Thread],
) -> &'a [MessageSummary] {
    let i = row.index() as usize;
    let of_row = if is_child(row) {
        messages.get(i).map(std::slice::from_ref)
    } else {
        threads.get(i).map(|t| t.messages.as_slice())
    };
    of_row.unwrap_or_default()
}

fn check_of(row: &gtk::ListBoxRow) -> Option<gtk::CheckButton> {
    check_place(row)?.first_child().and_downcast()
}

impl MailView {
    pub(super) fn setup_selection(self: &Rc<Self>) {
        let s = &self.selection;
        self.messages.set_selection_mode(gtk::SelectionMode::Multiple);

        let archive = gtk::Button::builder().icon_name("folder-download-symbolic").build();
        shortcuts::tooltip(&archive, tr("Archive"), Command::Archive);
        let delete = gtk::Button::builder().icon_name("user-trash-symbolic").build();
        shortcuts::tooltip(&delete, tr("Delete"), Command::Delete);
        shortcuts::tooltip(&s.snooze_menu, tr("Snooze"), Command::Snooze);
        let export = gtk::Button::builder().icon_name(crate::exporter::ICON).build();
        shortcuts::tooltip(&export, tr("Export…"), Command::SaveAs);
        for w in [
            archive.upcast_ref::<gtk::Widget>(),
            s.snooze_menu.upcast_ref(),
            delete.upcast_ref(),
            s.spam.upcast_ref(),
            s.move_menu.upcast_ref(),
            s.label_menu.upcast_ref(),
            s.read.upcast_ref(),
            s.star.upcast_ref(),
            export.upcast_ref(),
        ] {
            // Clicks leave the focus on the list, where the keys work.
            w.set_focus_on_click(false);
            s.buttons.append(w);
        }
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(tr("Cancel the selection (Esc)"))
            .focus_on_click(false)
            .build();
        if let Some(top) = s.count.parent().and_downcast::<gtk::Box>() {
            top.append(&close);
        }

        let on_click = |b: &gtk::Button, f: fn(&Rc<Self>)| {
            let weak = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    f(&v);
                }
            });
        };
        on_click(&archive, |v| v.act_selected(Action::Archive));
        on_click(&delete, |v| v.act_selected(Action::Delete));
        on_click(&s.read, |v| v.act_selected(Action::ToggleSeen));
        on_click(&s.star, |v| v.act_selected(Action::ToggleFlag));
        on_click(&s.spam, |v| v.act_selected(Action::Spam(!v.selected_in_junk())));
        on_click(&export, |v| {
            v.export_selected();
        });
        on_click(&close, |v| {
            v.unselect();
        });

        let weak = Rc::downgrade(self);
        s.toggle.connect_toggled(move |_| {
            if let Some(v) = weak.upgrade() {
                v.selection_mode_changed();
            }
        });
        let weak = Rc::downgrade(self);
        self.messages.connect_selected_rows_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                v.selection_changed();
            }
        });
        // The menus depend on what is selected when they are opened.
        let weak = Rc::downgrade(self);
        s.move_menu.set_create_popup_func(move |b| {
            let Some(v) = weak.upgrade() else { return };
            let folders: HashSet<i64> = v.selected_messages().iter().map(|m| m.folder_id).collect();
            let Some(&first) = folders.iter().next() else { return };
            let except = (folders.len() == 1).then_some(first);
            b.set_popover(Some(&v.move_popover(v.account_of_folder(first), except)));
        });
        let weak = Rc::downgrade(self);
        s.label_menu.set_create_popup_func(move |b| {
            let Some(v) = weak.upgrade() else { return };
            // Ticked: those that all of them have.
            let messages = v.selected_messages();
            let common: Vec<i64> = v
                .labels
                .borrow()
                .iter()
                .map(|l| l.id)
                .filter(|l| messages.iter().all(|m| m.labels.contains(l)))
                .collect();
            b.set_popover(Some(&v.label_popover(&common)));
        });

        // GtkListBox opens on a single click whatever the modifiers, so the clicks that select
        // are handled before it sees them.
        let click = &s.click;
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |g, _, x, y| {
            let Some(v) = weak.upgrade() else { return };
            v.selection.forget_press();
            let mods = g.current_event_state();
            let (add, extend) = (mods.contains(ADD), mods.contains(Mods::SHIFT_MASK));
            let mode = v.selection.toggle.is_active();
            if !(add || extend || mode) {
                return;
            }
            // The arrow of a conversation still expands it.
            let mut under = v.messages.pick(x, y, gtk::PickFlags::DEFAULT);
            while let Some(w) = under {
                if w.is::<gtk::ToggleButton>() {
                    return;
                }
                under = w.parent().filter(|p| p != v.messages.upcast_ref::<gtk::Widget>());
            }
            let Some(row) = v.messages.row_at_y(y as i32) else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            row.grab_focus();
            if extend {
                v.select_range(&row, add || mode);
            } else if row.is_selected() {
                // It may be the start of dragging the whole selection.
                v.selection.pressed.replace(Some(row));
            } else {
                v.toggle_row(&row);
            }
        });
        let weak = Rc::downgrade(self);
        click.connect_released(move |_, _, _, _| {
            let Some(v) = weak.upgrade() else { return };
            let row = v.selection.pressed.take();
            // The list may have been rebuilt meanwhile.
            if let Some(row) = row.filter(|r| r.index() >= 0) {
                v.toggle_row(&row);
            }
        });
        self.messages.add_controller(click.clone());

        // Fixed keys, like the arrows: Ctrl+A comes with GtkListBox and Escape cancels, with the
        // focus on the list or on the bar.
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let plain = !mods.intersects(ADD | Mods::SHIFT_MASK | Mods::ALT_MASK);
            let done = key == gtk::gdk::Key::Escape
                && plain
                && weak.upgrade().is_some_and(|v| v.unselect());
            if done { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        self.list_page.add_controller(keys);
    }

    /// Changes the selection in several steps and reacts once.
    pub(super) fn change_selection(&self, f: impl FnOnce()) {
        let before = self.selection.paused.replace(true);
        f();
        self.selection.paused.set(before);
        self.selection_changed();
    }

    fn message_at(&self, row: &gtk::ListBoxRow) -> Option<i64> {
        self.message_rows.borrow().get(usize::try_from(row.index()).ok()?).map(|m| m.id)
    }

    fn toggle_row(&self, row: &gtk::ListBoxRow) {
        self.selection.anchor.set(self.message_at(row));
        self.change_selection(|| {
            if !row.is_selected() {
                self.messages.select_row(Some(row));
                return;
            }
            self.messages.unselect_row(row);
            // Without one of its messages, the whole conversation is no longer selected.
            if is_child(row) {
                let above = (0..row.index()).rev().filter_map(|i| self.messages.row_at_index(i));
                if let Some(thread) = above.into_iter().find(|r| !is_child(r)) {
                    self.messages.unselect_row(&thread);
                }
            }
        });
    }

    /// Selects from the last clicked row to this one.
    fn select_range(&self, row: &gtk::ListBoxRow, add: bool) {
        let anchor = self.selection.anchor.get();
        let from = anchor
            .and_then(|id| self.message_rows.borrow().iter().position(|m| m.id == id))
            .map_or(row.index(), |i| i as i32);
        if anchor.is_none() {
            self.selection.anchor.set(self.message_at(row));
        }
        let (a, b) = (from.min(row.index()), from.max(row.index()));
        self.change_selection(|| {
            if !add {
                self.messages.unselect_all();
            }
            for r in (a..=b).filter_map(|i| self.messages.row_at_index(i)) {
                self.messages.select_row(Some(&r));
            }
        });
    }

    /// Back to one message at a time, with the open one selected. `false` if there was nothing
    /// to cancel.
    pub(super) fn unselect(&self) -> bool {
        let s = &self.selection;
        if !s.active.get() {
            return false;
        }
        // The bar is going away: its focus must not end up on any row, which would select it.
        if s.bar.focus_child().is_some() {
            self.focus_row(Focused(None, 0));
        }
        s.paused.set(true);
        s.toggle.set_active(false);
        self.messages.unselect_all();
        s.paused.set(false);
        s.active.set(false);
        self.show_checks();
        self.select_open_message();
        self.selection_changed();
        true
    }

    /// A row was opened: it is the only one selected. `false` if clicks are selecting instead.
    pub(super) fn row_opened(&self, row: &gtk::ListBoxRow) -> bool {
        if self.selection.toggle.is_active() {
            return false;
        }
        self.selection.anchor.set(self.message_at(row));
        self.selection.active.set(false);
        self.selection.paused.set(true);
        self.messages.unselect_all();
        self.messages.select_row(Some(row));
        self.selection.paused.set(false);
        self.selection_changed();
        true
    }

    fn selection_mode_changed(&self) {
        if self.selection.paused.get() {
            return;
        }
        if self.selection.toggle.is_active() {
            self.show_checks();
            // What was open is not something the user chose; what was already selected is.
            if !self.selection.active.replace(true) {
                self.messages.unselect_all();
            }
            self.selection_changed();
        } else {
            self.unselect();
        }
    }

    fn rows(&self) -> impl Iterator<Item = gtk::ListBoxRow> + '_ {
        (0..).map_while(|i| self.messages.row_at_index(i))
    }

    fn show_checks(&self) {
        let on = self.selection.toggle.is_active();
        for c in self.rows().filter_map(|r| check_of(&r)) {
            c.set_visible(on);
        }
    }

    /// Messages of the selected rows, without repetitions and as the list shows them.
    pub(super) fn selected_messages(&self) -> Vec<MessageSummary> {
        let (messages, threads) = (self.message_rows.borrow(), self.thread_rows.borrow());
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for row in self.messages.selected_rows() {
            for m in row_messages(&row, &messages, &threads) {
                if seen.insert(m.id) {
                    out.push(m.clone());
                }
            }
        }
        out
    }

    /// What dragging this row takes: the whole selection if the row is part of it; otherwise,
    /// only the row.
    pub(super) fn messages_to_drag(&self, row: &gtk::ListBoxRow) -> Vec<MessageSummary> {
        if self.selection.active.get() && row.is_selected() {
            return self.selected_messages();
        }
        let (messages, threads) = (self.message_rows.borrow(), self.thread_rows.borrow());
        row_messages(row, &messages, &threads).to_vec()
    }

    fn selection_changed(&self) {
        let s = &self.selection;
        if s.paused.get() {
            return;
        }
        let mode = s.toggle.is_active();
        for row in self.rows() {
            if let Some(c) = check_of(&row) {
                c.set_active(row.is_selected());
            }
        }
        // Once there have been several, the bar stays until nothing is selected: otherwise, with
        // one left, the actions would go to the open message, which may be another one.
        match self.messages.selected_rows().len() {
            0 => s.active.set(mode),
            1 => s.active.set(mode || s.active.get()),
            _ => s.active.set(true),
        }
        self.update_selection_bar();
    }

    pub(super) fn update_selection_bar(&self) {
        let s = &self.selection;
        self.update_reader_actions();
        s.bar.set_reveal_child(s.active.get());
        if !s.active.get() {
            return;
        }
        let messages = self.selected_messages();
        s.count.set_label(&match messages.len() {
            0 => tr("Choose messages").to_string(),
            1 => tr("1 selected").to_string(),
            n => trf!("{n} selected", n = n),
        });
        s.buttons.set_sensitive(!messages.is_empty());
        let unread = messages.iter().any(|m| !m.flags.seen);
        s.read.set_icon_name(if unread { "mail-read-symbolic" } else { "mail-unread-symbolic" });
        let text = if unread { tr("Mark as read") } else { tr("Mark as unread") };
        shortcuts::tooltip(&s.read, text, Command::ToggleRead);
        let star = messages.iter().any(|m| !m.flags.flagged);
        s.star.set_icon_name(if star { "starred-symbolic" } else { "non-starred-symbolic" });
        shortcuts::tooltip(
            &s.star,
            if star { tr("Star") } else { tr("Unstar") },
            Command::ToggleStar,
        );
        if self.selected_in_junk() {
            s.spam.set_icon_name("mail-mark-notjunk-symbolic");
            shortcuts::tooltip(&s.spam, tr("Not spam"), Command::NotSpam);
        } else {
            s.spam.set_icon_name("mail-mark-junk-symbolic");
            shortcuts::tooltip(&s.spam, tr("Spam"), Command::Spam);
        }
        let folders: HashSet<i64> = messages.iter().map(|m| m.folder_id).collect();
        let accounts: HashSet<i64> = folders.iter().map(|f| self.account_of_folder(*f)).collect();
        s.move_menu.set_sensitive(accounts.len() == 1);
        s.move_menu.set_tooltip_text(Some(if accounts.len() > 1 {
            tr("Only messages of the same account can be moved together")
        } else {
            tr("Move to…")
        }));
    }

    /// Are all the selected messages in Junk?
    fn selected_in_junk(&self) -> bool {
        let folders: HashSet<i64> = self.selected_messages().iter().map(|m| m.folder_id).collect();
        let store = self.service.store();
        !folders.is_empty()
            && folders
                .iter()
                .all(|f| store.folder(*f).is_ok_and(|f| f.role == Some(FolderRole::Junk)))
    }

    /// Takes the focus away from the list before emptying it. Otherwise GTK passes it from row to
    /// row as they disappear and ends up selecting only the last one that gets it.
    pub(super) fn take_focus(&self) -> Option<Focused> {
        let row = self.messages.focus_child().and_downcast::<gtk::ListBoxRow>()?;
        let window = self.messages.root().and_downcast::<gtk::Window>()?;
        // It may be the last focused child of the list with the focus elsewhere.
        let focused = gtk::prelude::GtkWindowExt::focus(&window)?;
        if focused != row && !focused.is_ancestor(&row) {
            return None;
        }
        let at = Focused(self.message_at(&row), row.index());
        gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        Some(at)
    }

    /// Gives the focus to the same message or, if it is gone, to the one in its place.
    pub(super) fn focus_row(&self, at: Focused) {
        let same = at.0.and_then(|id| {
            self.message_rows.borrow().iter().position(|m| m.id == id).map(|i| i as i32)
        });
        let last = self.message_rows.borrow().len() as i32 - 1;
        if let Some(row) = self.messages.row_at_index(same.unwrap_or(at.1.min(last)).max(0)) {
            row.grab_focus();
        }
    }

    /// Before rebuilding the list: what to select again. Nothing if it is going to show
    /// something else.
    pub(super) fn keep_selection(&self, search: Option<SearchCriteria>) -> Option<Kept> {
        let s = &self.selection;
        let listed = Some((self.current.get(), search));
        let same = s.listed.replace(listed.clone()) == listed;
        s.paused.set(true);
        if !same {
            s.anchor.set(None);
            s.active.set(false);
            s.toggle.set_active(false);
        }
        if !s.active.get() {
            return None;
        }
        let mut kept = Kept { threads: HashSet::new(), children: HashSet::new() };
        let (messages, threads) = (self.message_rows.borrow(), self.thread_rows.borrow());
        for row in self.messages.selected_rows() {
            let i = row.index() as usize;
            if is_child(&row) {
                kept.children.extend(messages.get(i).map(|m| m.id));
            } else if let Some(t) = threads.get(i) {
                kept.threads.extend(t.messages.iter().map(|m| m.id));
            }
        }
        Some(kept)
    }

    /// After rebuilding the list.
    pub(super) fn restore_selection(&self, kept: Option<Kept>) {
        match kept {
            Some(kept) => {
                let (messages, threads) = (self.message_rows.borrow(), self.thread_rows.borrow());
                for (i, row) in self.rows().enumerate() {
                    let selected = if is_child(&row) {
                        messages.get(i).is_some_and(|m| kept.children.contains(&m.id))
                    } else {
                        // A conversation with new mail is not selected again: nobody has seen
                        // that message, and it could end up deleted.
                        threads.get(i).is_some_and(|t| {
                            t.messages.iter().all(|m| kept.threads.contains(&m.id))
                        })
                    };
                    if selected {
                        self.messages.select_row(Some(&row));
                    }
                }
            }
            None => self.select_open_message(),
        }
        self.selection.paused.set(false);
        if !self.selection.toggle.is_active() && self.messages.selected_rows().is_empty() {
            self.selection.active.set(false);
        }
        if !self.selection.active.get() {
            self.select_open_message();
        }
        self.selection_changed();
    }

    /// Runs an action on the selected messages, asking first if they would be deleted for good.
    pub(super) fn act_selected(self: &Rc<Self>, action: Action) {
        let messages = self.selected_messages();
        if messages.is_empty() || self.selection.busy.get() {
            return;
        }
        let ids: Vec<i64> = messages.iter().map(|m| m.id).collect();
        let label = |label_id| {
            if messages.iter().all(|m| m.labels.contains(&label_id)) {
                BulkAction::RemoveLabel { label_id }
            } else {
                BulkAction::AddLabel { label_id }
            }
        };
        let action = match action {
            Action::Archive => BulkAction::Archive,
            Action::Delete => BulkAction::Delete,
            Action::Spam(true) => BulkAction::Spam,
            Action::Spam(false) => BulkAction::NotSpam,
            Action::Move(folder_id) => BulkAction::Move { folder_id },
            Action::ToggleSeen if messages.iter().any(|m| !m.flags.seen) => BulkAction::Read,
            Action::ToggleSeen => BulkAction::Unread,
            Action::ToggleFlag if messages.iter().any(|m| !m.flags.flagged) => BulkAction::Star,
            Action::ToggleFlag => BulkAction::Unstar,
            Action::ToggleLabel(id) => label(id),
            Action::ClearLabels => BulkAction::ClearLabels,
        };
        let forever = match action {
            BulkAction::Delete => self.service.count_deleted_forever(&ids).unwrap_or(ids.len()),
            _ => 0,
        };
        if forever == 0 {
            self.run_bulk(ids, action);
            return;
        }
        let heading = match forever {
            1 => tr("Delete 1 message permanently?").to_string(),
            n => trf!("Delete {n} messages permanently?", n = n),
        };
        let alert = adw::AlertDialog::new(Some(&heading), Some(tr("This cannot be undone.")));
        alert.add_responses(&[("cancel", tr("Cancel")), ("delete", tr("Delete"))]);
        alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        let v = self.clone();
        alert.connect_response(Some("delete"), move |_, _| v.run_bulk(ids.clone(), action));
        alert.present(Some(&self.toasts));
    }

    pub(super) fn run_bulk(self: &Rc<Self>, ids: Vec<i64>, action: BulkAction) {
        if self.selection.busy.replace(true) {
            return;
        }
        let (v, svc) = (self.clone(), self.service.clone());
        glib::spawn_future_local(async move {
            let sent = ids.clone();
            let r = run_bg(async move { svc.bulk(&sent, action).await.map_err(|e| e.to_string()) })
                .await;
            v.selection.busy.set(false);
            let toast = |text: &str, seconds| {
                v.toasts.add_toast(adw::Toast::builder().title(text).timeout(seconds).build());
            };
            match r {
                Ok(report) => {
                    v.bulk_done(&ids, action, &report);
                    if let Some(text) = report.failure() {
                        toast(&text, 8);
                    } else if let Some(text) = done_text(action, report.done) {
                        toast(&text, 5);
                    }
                }
                Err(e) => {
                    v.update_selection_bar();
                    toast(&e, 6);
                }
            }
        });
    }

    fn bulk_done(self: &Rc<Self>, ids: &[i64], action: BulkAction, report: &BulkReport) {
        let open = self.current_message.borrow().as_ref().map(|(m, _)| m.id);
        if let Some(id) = open.filter(|id| ids.contains(id)) {
            let gone = self.service.store().message(id).is_err();
            if gone { self.clear_reader() } else { self.refresh_open_message(id) }
        }
        // Dragging a message that is not selected leaves the selection as it was.
        let selected = self.selected_messages().iter().all(|m| ids.contains(&m.id));
        // What failed stays selected, to try again.
        self.load_messages();
        self.refresh_folder_counts();
        if selected && done_text(action, report.done).is_some() && report.failed == 0 {
            self.unselect();
        }
    }
}

/// What to say afterwards; nothing if it can be seen in the list.
fn done_text(action: BulkAction, n: usize) -> Option<String> {
    let one = n == 1;
    Some(match action {
        BulkAction::Archive if one => tr("1 message archived").into(),
        BulkAction::Archive => trf!("{n} messages archived", n = n),
        BulkAction::Delete if one => tr("1 message deleted").into(),
        BulkAction::Delete => trf!("{n} messages deleted", n = n),
        BulkAction::Move { .. } if one => tr("1 message moved").into(),
        BulkAction::Move { .. } => trf!("{n} messages moved", n = n),
        BulkAction::Spam if one => tr("1 message moved to junk. The filter has learned.").into(),
        BulkAction::Spam => trf!("{n} messages moved to junk. The filter has learned.", n = n),
        BulkAction::NotSpam if one => {
            tr("1 message returned to the inbox. The filter has learned.").into()
        }
        BulkAction::NotSpam => {
            trf!("{n} messages returned to the inbox. The filter has learned.", n = n)
        }
        _ => return None,
    })
}
