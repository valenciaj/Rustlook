// SPDX-License-Identifier: GPL-3.0-or-later
//! Dragging messages from the list to a folder of the sidebar.

use super::{Entry, MailView};
use adw::prelude::*;
use gtk::{gdk, glib};
use rustlook_core::{Folder, MessageSummary};
use rustlook_i18n::{tr, trf};
use rustlook_service::bulk::BulkAction;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

/// Distance to the edge of the sidebar at which it scrolls, and how much each time.
const EDGE: f64 = 36.0;
const STEP: f64 = 8.0;

/// Messages being dragged. Its own type, so that nothing else can be dropped on a folder.
#[derive(Clone, Debug, glib::Boxed)]
#[boxed_type(name = "RustlookDraggedMessages")]
struct Dragged {
    ids: Vec<i64>,
    /// Folders they are in, and the accounts of those folders.
    folders: HashSet<i64>,
    accounts: HashSet<i64>,
}

impl Dragged {
    /// Like the "Move to…" menu: only within the same account and to another folder.
    fn fits(&self, folder: &Folder) -> bool {
        self.accounts.iter().all(|a| *a == folder.account_id)
            && self.folders.iter().any(|f| *f != folder.id)
    }
}

/// Scrolls the sidebar while something is held near its top or bottom edge.
#[derive(Default)]
struct Scroller {
    step: Cell<f64>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl Scroller {
    fn stop(&self) {
        self.step.set(0.0);
        if let Some(t) = self.timer.take() {
            t.remove();
        }
    }

    /// `y` is relative to the content of `area`.
    fn update(self: &Rc<Self>, area: &gtk::ScrolledWindow, y: f64) {
        let adj = area.vadjustment();
        self.step.set(scroll_step(y - adj.value(), adj.page_size()));
        if self.step.get() == 0.0 {
            self.stop();
        } else if self.timer.borrow().is_none() {
            let (weak, area) = (Rc::downgrade(self), area.downgrade());
            let timer = glib::timeout_add_local(Duration::from_millis(16), move || {
                let (Some(s), Some(area)) = (weak.upgrade(), area.upgrade()) else {
                    return glib::ControlFlow::Break;
                };
                let adj = area.vadjustment();
                adj.set_value(adj.value() + s.step.get());
                glib::ControlFlow::Continue
            });
            self.timer.replace(Some(timer));
        }
    }
}

fn scroll_step(y: f64, height: f64) -> f64 {
    if y < EDGE {
        -STEP
    } else if y > height - EDGE {
        STEP
    } else {
        0.0
    }
}

impl MailView {
    pub(super) fn setup_drag(self: &Rc<Self>) {
        // COPY is for other programs, which get the subjects as text.
        // In the capture phase, like the clicks that select: these consume the press.
        let source = gtk::DragSource::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .actions(gdk::DragAction::MOVE | gdk::DragAction::COPY)
            .build();
        let dragged: Rc<RefCell<Vec<MessageSummary>>> = Rc::default();
        let (weak, messages) = (Rc::downgrade(self), dragged.clone());
        source.connect_prepare(move |_, _, y| {
            let v = weak.upgrade()?;
            let list = v.messages_to_drag(&v.messages.row_at_y(y as i32)?);
            if list.is_empty() {
                return None;
            }
            v.selection.forget_press();
            let folders: HashSet<i64> = list.iter().map(|m| m.folder_id).collect();
            let value = Dragged {
                ids: list.iter().map(|m| m.id).collect(),
                accounts: folders.iter().map(|f| v.account_of_folder(*f)).collect(),
                folders,
            };
            let subjects: Vec<&str> = list.iter().map(|m| m.subject.as_str()).collect();
            // The text is also needed on macOS, which ignores drags without a type it knows.
            let content = gdk::ContentProvider::new_union(&[
                gdk::ContentProvider::for_value(&value.to_value()),
                gdk::ContentProvider::for_value(&subjects.join("\n").to_value()),
            ]);
            messages.replace(list);
            Some(content)
        });
        source.connect_drag_begin(move |_, drag| {
            if let Ok(icon) = gtk::DragIcon::for_drag(drag).downcast::<gtk::DragIcon>() {
                icon.set_child(Some(&drag_icon(&dragged.take())));
            }
            drag.set_hotspot(-12, -12);
        });
        self.messages.add_controller(source.clone());
        // The clicks that select claim the press; grouped, the drag can go on with it.
        source.group_with(self.selection.click());

        let target = gtk::DropTarget::new(Dragged::static_type(), gdk::DragAction::MOVE);
        // To know what is being dragged before it is dropped.
        target.set_preload(true);
        let scroller = Rc::new(Scroller::default());
        let (weak, s) = (Rc::downgrade(self), scroller.clone());
        target.connect_motion(move |t, _, y| {
            let Some(v) = weak.upgrade() else { return gdk::DragAction::empty() };
            if let Some(area) = v.sidebar_scroll() {
                s.update(&area, y);
            }
            let value = t.value().and_then(|d| d.get::<Dragged>().ok());
            match value.and_then(|d| v.drop_folder(&d, y)) {
                Some((row, _)) => {
                    v.folders.drag_highlight_row(&row);
                    gdk::DragAction::MOVE
                }
                None => {
                    v.folders.drag_unhighlight_row();
                    gdk::DragAction::empty()
                }
            }
        });
        let (weak, s) = (Rc::downgrade(self), scroller.clone());
        target.connect_leave(move |_| {
            s.stop();
            if let Some(v) = weak.upgrade() {
                v.folders.drag_unhighlight_row();
            }
        });
        let weak = Rc::downgrade(self);
        target.connect_drop(move |_, value, _, y| {
            scroller.stop();
            let (Some(v), Ok(d)) = (weak.upgrade(), value.get::<Dragged>()) else { return false };
            v.folders.drag_unhighlight_row();
            let Some((_, folder_id)) = v.drop_folder(&d, y) else { return false };
            if v.selection.busy() {
                return false;
            }
            v.run_bulk(d.ids, BulkAction::Move { folder_id });
            true
        });
        self.folders.add_controller(target);
        self.folders.add_css_class("folder-drop");
        install_css();
    }

    fn sidebar_scroll(&self) -> Option<gtk::ScrolledWindow> {
        self.folders.ancestor(gtk::ScrolledWindow::static_type()).and_downcast()
    }

    /// Folder at that height of the sidebar, if the messages can be moved to it.
    fn drop_folder(&self, dragged: &Dragged, y: f64) -> Option<(gtk::ListBoxRow, i64)> {
        let row = self.folders.row_at_y(y as i32)?;
        let entry = self.entries.borrow().get(row.index() as usize).copied().flatten();
        let Some(Entry::Folder(id)) = entry else { return None };
        let folder = self.service.store().folder(id).ok()?;
        dragged.fits(&folder).then_some((row, id))
    }
}

/// The folder is highlighted, not the whole sidebar.
fn install_css() {
    thread_local!(static DONE: Cell<bool> = const { Cell::new(false) });
    if DONE.replace(true) {
        return;
    }
    let Some(display) = gdk::Display::default() else { return };
    let css = gtk::CssProvider::new();
    css.load_from_string(
        "list.folder-drop:drop(active) { box-shadow: none; } \
         list.folder-drop > row:drop(active) { background-color: @accent_bg_color; \
         color: @accent_fg_color; box-shadow: none; }",
    );
    gtk::style_context_add_provider_for_display(
        &display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// What is seen next to the pointer: the subject or how many messages there are.
fn drag_icon(messages: &[MessageSummary]) -> gtk::Widget {
    let text = match messages {
        [m] if m.subject.is_empty() => tr("(no subject)").to_string(),
        [m] => m.subject.clone(),
        _ => trf!("{n} messages", n = messages.len()),
    };
    let content = gtk::Box::builder().spacing(8).css_classes(["card", "toolbar"]).build();
    content.append(&gtk::Image::from_icon_name("mail-unread-symbolic"));
    content.append(
        &gtk::Label::builder()
            .label(text)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(32)
            .build(),
    );
    content.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: i64, account_id: i64) -> Folder {
        Folder {
            id,
            account_id,
            path: "x".into(),
            name: "x".into(),
            role: None,
            unread_count: 0,
            total_count: 0,
        }
    }

    #[test]
    fn only_to_another_folder_of_the_account() {
        let d = |folders: &[i64], accounts: &[i64]| Dragged {
            ids: vec![1],
            folders: folders.iter().copied().collect(),
            accounts: accounts.iter().copied().collect(),
        };
        assert!(d(&[1], &[1]).fits(&folder(2, 1)));
        assert!(!d(&[1], &[1]).fits(&folder(1, 1)));
        // Some of them are elsewhere: those are moved.
        assert!(d(&[1, 2], &[1]).fits(&folder(1, 1)));
        assert!(!d(&[1], &[1]).fits(&folder(5, 2)));
        assert!(!d(&[1, 5], &[1, 2]).fits(&folder(2, 1)));
    }

    #[test]
    fn scrolls_near_the_edges() {
        assert!(scroll_step(5.0, 400.0) < 0.0);
        assert_eq!(scroll_step(200.0, 400.0), 0.0);
        assert!(scroll_step(395.0, 400.0) > 0.0);
    }
}
