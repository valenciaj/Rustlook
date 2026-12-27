// SPDX-License-Identifier: GPL-3.0-or-later
//! Rows of the task dialog for what it is part of, what it waits for and its labels.

use crate::icons::RowIcon;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::{NewTask, Task};
use rustlook_i18n::tr;
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

pub struct Relations {
    service: Arc<Service>,
    /// The task being edited.
    id: Option<i64>,
    parent: adw::ComboRow,
    /// UID of each entry of `parent`.
    parents: RefCell<Vec<Option<String>>>,
    waits: adw::ExpanderRow,
    wait_rows: RefCell<Vec<adw::ActionRow>>,
    labels: adw::ExpanderRow,
    new_label: adw::EntryRow,
    chosen: RefCell<Chosen>,
    /// The rows are being filled in, not used.
    filling: Cell<bool>,
}

#[derive(Default)]
struct Chosen {
    parent: Option<String>,
    depends_on: Vec<String>,
    labels: Vec<String>,
}

fn toggle(list: &mut Vec<String>, value: &str, on: bool) {
    list.retain(|v| v != value);
    if on {
        list.push(value.into());
    }
}

/// Row with a checkbox; a click anywhere on it changes it.
fn check_row(text: &str, on: bool, changed: impl Fn(bool) + 'static) -> adw::ActionRow {
    let check = gtk::CheckButton::builder().active(on).valign(gtk::Align::Center).build();
    check.connect_toggled(move |c| changed(c.is_active()));
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(text).as_str())
        .activatable_widget(&check)
        .build();
    row.add_prefix(&check);
    row
}

impl Relations {
    /// `parent_uid`: the task in which a new one is created.
    pub fn new(
        service: &Arc<Service>,
        existing: Option<&Task>,
        parent_uid: Option<String>,
        labels: Vec<String>,
    ) -> Rc<Self> {
        let chosen = match existing {
            Some(t) => Chosen {
                parent: t.task.parent_uid.clone(),
                depends_on: t.task.depends_on.clone(),
                labels: t.task.labels.clone(),
            },
            None => Chosen { parent: parent_uid, labels, ..Default::default() },
        };
        let this = Rc::new(Self {
            service: service.clone(),
            id: existing.map(|t| t.id),
            parent: adw::ComboRow::builder()
                .title(tr("Part of"))
                .build()
                .with_icon("view-list-symbolic"),
            parents: RefCell::default(),
            waits: adw::ExpanderRow::builder()
                .title(tr("Waits for"))
                .build()
                .with_icon("media-playback-pause-symbolic"),
            wait_rows: RefCell::default(),
            labels: adw::ExpanderRow::builder()
                .title(tr("Labels"))
                .build()
                .with_icon("user-bookmarks-symbolic"),
            new_label: adw::EntryRow::builder()
                .title(tr("Another label"))
                .show_apply_button(true)
                .build(),
            chosen: RefCell::new(chosen),
            filling: Cell::new(false),
        });
        let weak = Rc::downgrade(&this);
        this.parent.connect_selected_notify(move |row| {
            let Some(r) = weak.upgrade().filter(|r| !r.filling.get()) else { return };
            let uid = r.parents.borrow().get(row.selected() as usize).cloned().flatten();
            r.chosen.borrow_mut().parent = uid;
        });
        this.fill_labels();
        this
    }

    pub fn rows(&self) -> [&gtk::Widget; 3] {
        [self.parent.upcast_ref(), self.waits.upcast_ref(), self.labels.upcast_ref()]
    }

    /// Offers the tasks of a list.
    pub fn show_list(self: &Rc<Self>, calendar_id: i64) {
        let tasks = self.service.tasks(Some(calendar_id), Some(true)).unwrap_or_default();
        let graph = self.service.store().task_graph().ok();
        let related = |f: fn(&rustlook_core::TaskGraph, i64) -> Vec<i64>| {
            self.id.zip(graph.as_ref()).map(|(id, g)| f(g, id)).unwrap_or_default()
        };
        let inside = related(rustlook_core::TaskGraph::descendants);
        let above = related(rustlook_core::TaskGraph::ancestors);
        let offer = |t: &&Task, chosen: bool| {
            Some(t.id) != self.id && !inside.contains(&t.id) && (chosen || t.task.status.is_open())
        };

        self.filling.set(true);
        let chosen_parent = self.chosen.borrow().parent.clone();
        let parents: Vec<&Task> = tasks
            .iter()
            .filter(|t| offer(t, chosen_parent.as_ref() == Some(&t.task.uid)))
            .collect();
        let mut names = vec![tr("Nothing: it is a main task")];
        names.extend(parents.iter().map(|t| t.task.summary.as_str()));
        self.parent.set_model(Some(&gtk::StringList::new(&names)));
        let uids: Vec<_> =
            std::iter::once(None).chain(parents.iter().map(|t| Some(t.task.uid.clone()))).collect();
        let selected = uids.iter().position(|u| *u == chosen_parent).unwrap_or(0);
        self.parent.set_selected(selected as u32);
        self.parent.set_visible(uids.len() > 1);
        *self.parents.borrow_mut() = uids;
        self.filling.set(false);

        for row in self.wait_rows.take() {
            self.waits.remove(&row);
        }
        let depends_on = self.chosen.borrow().depends_on.clone();
        for t in &tasks {
            let on = depends_on.contains(&t.task.uid);
            let is_parent = chosen_parent.as_ref() == Some(&t.task.uid);
            if !offer(&t, on) || is_parent || above.contains(&t.id) {
                continue;
            }
            let (weak, uid) = (Rc::downgrade(self), t.task.uid.clone());
            let row = check_row(&t.task.summary, on, move |on| {
                if let Some(r) = weak.upgrade() {
                    toggle(&mut r.chosen.borrow_mut().depends_on, &uid, on);
                    r.show_waits();
                }
            });
            self.waits.add_row(&row);
            self.wait_rows.borrow_mut().push(row);
        }
        self.waits.set_visible(!self.wait_rows.borrow().is_empty());
        self.show_waits();
    }

    fn show_waits(&self) {
        let n = self.chosen.borrow().depends_on.len();
        self.waits.set_subtitle(&match n {
            0 => tr("It can be done at any time").to_string(),
            1 => tr("1 task to finish before").into(),
            n => rustlook_i18n::trf!("{n} tasks to finish before", n = n),
        });
    }

    fn fill_labels(self: &Rc<Self>) {
        // Those of the mail and those already used in tasks.
        let mut names: Vec<String> = self.chosen.borrow().labels.clone();
        let mail = self.service.store().labels().unwrap_or_default();
        let tasks = self.service.tasks(None, Some(true)).unwrap_or_default();
        let used = tasks.into_iter().flat_map(|t| t.task.labels);
        for name in mail.into_iter().map(|l| l.name).chain(used) {
            if !names.iter().any(|n| n.to_lowercase() == name.to_lowercase()) {
                names.push(name);
            }
        }
        let chosen = self.chosen.borrow().labels.clone();
        self.labels.add_row(&self.new_label);
        for name in names {
            self.add_label_row(&name, chosen.contains(&name));
        }
        let weak = Rc::downgrade(self);
        self.new_label.connect_apply(move |_| {
            if let Some(r) = weak.upgrade() {
                r.take_new_label();
            }
        });
        self.show_labels();
    }

    /// Adds the label that is written, if any.
    fn take_new_label(self: &Rc<Self>) {
        let name = self.new_label.text().split_whitespace().collect::<Vec<_>>().join(" ");
        self.new_label.set_text("");
        let lower = name.to_lowercase();
        let repeated = self.chosen.borrow().labels.iter().any(|l| l.to_lowercase() == lower);
        if name.is_empty() || repeated {
            return;
        }
        self.chosen.borrow_mut().labels.push(name.clone());
        self.add_label_row(&name, true);
        self.show_labels();
    }

    fn add_label_row(self: &Rc<Self>, name: &str, on: bool) {
        let (weak, label) = (Rc::downgrade(self), name.to_string());
        self.labels.add_row(&check_row(name, on, move |on| {
            if let Some(r) = weak.upgrade() {
                toggle(&mut r.chosen.borrow_mut().labels, &label, on);
                r.show_labels();
            }
        }));
    }

    fn show_labels(&self) {
        let text = self.chosen.borrow().labels.join(", ");
        self.labels.set_subtitle(glib::markup_escape_text(&text).as_str());
    }

    pub fn apply(self: &Rc<Self>, t: &mut NewTask) {
        // Written, but without pressing Enter.
        self.take_new_label();
        let c = self.chosen.borrow();
        t.parent_uid = c.parent.clone();
        t.depends_on = c.depends_on.clone();
        t.labels = c.labels.clone();
    }
}
