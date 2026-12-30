// SPDX-License-Identifier: GPL-3.0-or-later
//! Tasks view: the lists on the left (see `task_lists`), which the interface calls groups, and, on
//! the right, quick add on top and the tasks of the chosen one, or of all of them in sections
//! (with a checkbox to mark them as done). Also the due notifications and the clean-up of
//! completed ones.

use crate::notifications;
use crate::shortcuts::{self, Command};
use crate::task_dialog::{Start, progress_text};
use crate::task_lists::LabelColors;
use adw::prelude::*;
use chrono::{DateTime, Local, Utc};
use gtk::gio::NotificationPriority;
use gtk::glib;
use rustlook_core::{NewTask, Task, TaskList, TaskStatus};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use rustlook_service::notices::Notice;
use rustlook_service::tasks::task_tree;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

pub(crate) struct TasksView {
    pub(crate) service: Arc<Service>,
    pub(crate) toasts: adw::ToastOverlay,
    pub(crate) sidebar: gtk::ListBox,
    /// What each sidebar row shows (`None` = heading).
    pub(crate) rows: RefCell<Vec<Option<Source>>>,
    pub(crate) source: RefCell<Source>,
    pub(crate) list_menu: gtk::MenuButton,
    /// "Delete" in that menu.
    pub(crate) list_delete: OnceCell<gtk::Button>,
    pub(crate) split: adw::NavigationSplitView,
    /// The tasks: one box, or a heading and a box for each group.
    board: gtk::Box,
    quick: adw::EntryRow,
    title: adw::WindowTitle,
    show_closed: gtk::ToggleButton,
    /// Of the chosen list.
    progress: gtk::ProgressBar,
}

impl TasksView {
    /// A new task starts in what is being shown.
    fn start(&self) -> Start {
        let labels = match &*self.source.borrow() {
            Source::Label(l) => vec![l.clone()],
            _ => Vec::new(),
        };
        Start { list: self.chosen_list(), labels, ..Default::default() }
    }
}

/// Which tasks are shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    All,
    List(i64),
    Label(String),
}

/// Due date text and whether it is already overdue.
pub fn due_text(t: &NewTask, now: DateTime<Utc>) -> Option<(String, bool)> {
    let due = t.due?;
    let today = now.with_timezone(&Local).date_naive();
    let (day, hour) = if t.all_day {
        (due.date_naive(), None)
    } else {
        let l = due.with_timezone(&Local);
        (l.date_naive(), Some(l.format("%H:%M").to_string()))
    };
    let day_txt = match (day - today).num_days() {
        0 => tr("today").to_string(),
        1 => tr("tomorrow").to_string(),
        -1 => tr("yesterday").to_string(),
        _ => day.format("%d/%m/%Y").to_string(),
    };
    let when = match hour {
        Some(h) => trf!("{day_txt} at {h}", day_txt = day_txt, h = h),
        None => day_txt,
    };
    let overdue = t.overdue(now);
    Some((
        if overdue { trf!("Was due {when}", when = when) } else { trf!("Due {when}", when = when) },
        overdue,
    ))
}

impl TasksView {
    pub(crate) fn refresh(self: &Rc<Self>) {
        let lists = self.service.task_lists().unwrap_or_default();
        let all = self.service.tasks(None, Some(true)).unwrap_or_default();
        // First, since the chosen list may be gone.
        self.refresh_lists(&lists, &all);
        let source = self.source.borrow().clone();
        let list = lists.iter().find(|l| Some(l.calendar.id) == self.chosen_list());
        self.title.set_title(match &source {
            Source::Label(l) => l,
            _ => list.map_or(tr("Tasks"), |l| &l.calendar.calendar.name),
        });
        let progress = list.filter(|l| l.total > 0).map(|l| l.progress);
        self.progress.set_visible(progress.is_some());
        self.progress.set_fraction(f64::from(progress.unwrap_or(0)) / 100.0);
        // Where what is typed goes, since with all of them on screen it cannot be told.
        let target = list.or(lists.first()).filter(|_| lists.len() > 1);
        self.quick.set_title(&target.map_or(tr("Add a task").to_string(), |l| {
            trf!("Add a task to “{}”", glib::markup_escape_text(&l.calendar.calendar.name))
        }));
        while let Some(w) = self.board.first_child() {
            self.board.remove(&w);
        }
        let shown = |t: &&Task| {
            (self.show_closed.is_active() || t.task.status.is_open())
                && match &source {
                    Source::All => true,
                    Source::List(id) => t.task.calendar_id == *id,
                    Source::Label(l) => t.task.has_label(l),
                }
        };
        let tasks: Vec<Task> = all.iter().filter(shown).cloned().collect();
        let open = tasks.iter().filter(|t| t.task.status.is_open()).count();
        let mut subtitle = match open {
            0 => tr("Nothing pending").to_string(),
            1 => tr("1 pending").to_string(),
            n => trf!("{n} pending", n = n),
        };
        if let Some(p) = progress {
            subtitle += &format!(" · {p} %");
        }
        self.title.set_subtitle(&subtitle);
        let context = Context {
            names: all.iter().map(|t| (key(t), t.task.summary.clone())).collect(),
            colors: LabelColors::new(&self.service),
            now: Utc::now(),
            source,
            lists,
        };
        if context.source != Source::All || context.lists.len() < 2 {
            self.board.append(&self.section(tasks, &context));
            return;
        }
        let mut by_list: HashMap<i64, Vec<Task>> = HashMap::new();
        for t in tasks {
            by_list.entry(t.task.calendar_id).or_default().push(t);
        }
        for l in &context.lists {
            let tasks = by_list.remove(&l.calendar.id).unwrap_or_default();
            // Calendars that also accept tasks only take up room if they have some.
            if tasks.is_empty() && l.calendar.events {
                continue;
            }
            self.board.append(&self.group_heading(l));
            self.board.append(&self.section(tasks, &context));
        }
        if self.board.first_child().is_none() {
            self.board.append(&self.section(Vec::new(), &context));
        }
    }

    /// Box with some tasks, or saying that there are none.
    fn section(self: &Rc<Self>, tasks: Vec<Task>, context: &Context) -> gtk::ListBox {
        let list = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .valign(gtk::Align::Start)
            .build();
        if tasks.is_empty() {
            let row = adw::ActionRow::builder().title(tr("No tasks")).activatable(false).build();
            // In a section, what is typed above may go to another group.
            if context.source != Source::All || context.lists.len() < 2 {
                row.set_subtitle(tr("Type above to add one."));
            }
            list.append(&row);
        }
        for (depth, t) in task_tree(tasks) {
            list.append(&task_row(self, t, depth, context));
        }
        list
    }

    /// Name of a group, which opens it, its progress and a button to add tasks to it.
    fn group_heading(self: &Rc<Self>, l: &TaskList) -> gtk::Box {
        let id = l.calendar.id;
        let name = &l.calendar.calendar.name;
        let label = gtk::Label::builder()
            .label(name)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let open = gtk::Button::builder()
            .child(&label)
            .tooltip_text(tr("Open the group"))
            .css_classes(["flat"])
            .build();
        let v = self.clone();
        open.connect_clicked(move |_| v.open_group(id));
        let progress = gtk::Label::builder()
            .label(if l.total > 0 { format!("{} %", l.progress) } else { String::new() })
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["dim-label", "numeric"])
            .build();
        let add = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(trf!("Add a task to “{}”", name))
            .css_classes(["flat"])
            .build();
        let v = self.clone();
        add.connect_clicked(move |_| v.open_group(id));
        let heading = gtk::Box::builder().spacing(6).margin_top(6).build();
        heading.append(&open);
        heading.append(&progress);
        heading.append(&add);
        heading
    }

    /// Shows a group, ready to type its tasks one after another.
    pub(crate) fn open_group(self: &Rc<Self>, id: i64) {
        self.source.replace(Source::List(id));
        self.split.set_show_content(true);
        // Once the button pressed, or the dialog that created it, is gone.
        let v = self.clone();
        glib::idle_add_local_once(move || {
            v.refresh();
            v.quick.grab_focus();
        });
    }

    fn set_done(self: &Rc<Self>, id: i64, done: bool) {
        let status = if done { TaskStatus::Completed } else { TaskStatus::NeedsAction };
        let res = self.service.store().set_task_status(id, status);
        if let Err(e) = res {
            self.toast(&e.to_string());
        }
        // Let the change be seen for a moment before reordering.
        let v = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || v.refresh());
    }
}

type Key = (i64, String);

fn key(t: &Task) -> Key {
    (t.task.calendar_id, t.task.uid.clone())
}

/// What the rows need to know of the rest.
struct Context {
    lists: Vec<TaskList>,
    /// Titles of all the tasks.
    names: HashMap<Key, String>,
    colors: LabelColors,
    source: Source,
    now: DateTime<Utc>,
}

/// Second line of a row, and whether it is overdue.
fn details(t: &Task, depth: usize, c: &Context) -> (String, bool) {
    let task = &t.task;
    let name = |uid: &String| c.names.get(&(task.calendar_id, uid.clone()));
    let mut parts = Vec::new();
    let mut overdue = false;
    if let Some((txt, late)) = due_text(task, c.now) {
        parts.push(txt);
        overdue = late;
    }
    match t.state.waiting_for.iter().filter_map(name).collect::<Vec<_>>()[..] {
        [] => {}
        [one] => parts.push(trf!("waits for “{}”", one)),
        [first, ref rest @ ..] => parts.push(trf!("waits for “{}” and {} more", first, rest.len())),
    }
    match task.status {
        TaskStatus::Cancelled => parts.push(tr("cancelled").into()),
        _ if t.state.subtasks > 0 => parts.push(progress_text(&t.state)),
        TaskStatus::InProcess => parts.push(trf!("in progress, {} %", task.percent)),
        _ => {}
    }
    // Its main task is not above it.
    if depth == 0
        && let Some(parent) = task.parent_uid.as_ref().and_then(name)
    {
        parts.push(trf!("part of “{}”", parent));
    }
    // Otherwise, its group is in the title or above it.
    if matches!(c.source, Source::Label(_))
        && c.lists.len() > 1
        && let Some(l) = c.lists.iter().find(|l| l.calendar.id == task.calendar_id)
    {
        parts.push(l.calendar.calendar.name.clone());
    }
    (parts.join(" · "), overdue)
}

fn task_row(view: &Rc<TasksView>, t: Task, depth: usize, c: &Context) -> adw::ActionRow {
    let task = &t.task;
    let (subtitle, overdue) = details(&t, depth, c);
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(&task.summary).as_str())
        .subtitle(glib::markup_escape_text(&subtitle).as_str())
        .activatable(true)
        .build();
    if overdue {
        row.add_css_class("error");
    }
    if !task.status.is_open() {
        row.add_css_class("dim-label");
    }
    let waiting = !t.state.waiting_for.is_empty();
    let check = gtk::CheckButton::builder()
        .active(task.status == TaskStatus::Completed)
        .valign(gtk::Align::Center)
        .sensitive(!waiting)
        .tooltip_text(if waiting {
            tr("Another task has to be finished first")
        } else {
            tr("Done")
        })
        .build();
    row.add_prefix(&check);
    if depth > 0 {
        // Up to a limit, so that there is room for the title.
        let indent = 32 * depth.min(6) as i32;
        row.add_prefix(&gtk::Box::builder().width_request(indent).build());
    }
    if !task.labels.is_empty() {
        let chips: Vec<String> = task
            .labels
            .iter()
            .map(|l| {
                let dot = crate::labels::dot_markup(c.colors.of(l));
                format!("{dot} {}", glib::markup_escape_text(l))
            })
            .collect();
        row.add_suffix(
            &gtk::Label::builder()
                .use_markup(true)
                .label(chips.join("  "))
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(28)
                .css_classes(["caption"])
                .build(),
        );
    }
    if task.status.is_open() && (t.state.subtasks > 0 || t.state.progress > 0) {
        row.add_suffix(
            &gtk::ProgressBar::builder()
                .fraction(f64::from(t.state.progress) / 100.0)
                .width_request(64)
                .valign(gtk::Align::Center)
                .tooltip_text(format!("{} %", t.state.progress))
                .build(),
        );
    }
    if (1..=4).contains(&task.priority) {
        row.add_suffix(
            &gtk::Image::builder()
                .icon_name("emblem-important-symbolic")
                .tooltip_text(tr("High priority"))
                .build(),
        );
    }
    if task.status.is_open() {
        let add = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(tr("Add a subtask"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let v = view.clone();
        let start = Start {
            list: Some(task.calendar_id),
            parent_uid: Some(task.uid.clone()),
            ..Default::default()
        };
        add.connect_clicked(move |b| {
            let v2 = v.clone();
            crate::task_dialog::present(b, &v.service, None, start.clone(), move || v2.refresh());
        });
        row.add_suffix(&add);
    }
    {
        let (v, id) = (view.clone(), t.id);
        check.connect_toggled(move |c| v.set_done(id, c.is_active()));
    }
    {
        let v = view.clone();
        row.connect_activated(move |r| {
            let v2 = v.clone();
            let start = Start::default();
            crate::task_dialog::present(r, &v.service, Some(t.clone()), start, move || {
                v2.refresh()
            });
        });
    }
    row
}

pub fn build(service: &Arc<Service>) -> gtk::Widget {
    let board = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let quick = adw::EntryRow::builder().title(tr("Add a task")).show_apply_button(true).build();
    let title = adw::WindowTitle::new(tr("Tasks"), "");
    let show_closed = gtk::ToggleButton::builder()
        .icon_name("object-select-symbolic")
        .tooltip_text(tr("Show completed"))
        .active(service.settings().tasks.show_completed)
        .build();
    let progress = gtk::ProgressBar::builder()
        .visible(false)
        .tooltip_text(tr("Progress of the group"))
        .build();
    let toasts = adw::ToastOverlay::new();
    let sidebar = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let list_menu = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(tr("Group options"))
        .build();
    let split = adw::NavigationSplitView::builder().max_sidebar_width(260.0).build();
    let view = Rc::new(TasksView {
        service: service.clone(),
        toasts: toasts.clone(),
        sidebar,
        rows: RefCell::default(),
        source: RefCell::new(Source::All),
        list_menu: list_menu.clone(),
        list_delete: OnceCell::new(),
        split: split.clone(),
        board: board.clone(),
        quick: quick.clone(),
        title: title.clone(),
        show_closed: show_closed.clone(),
        progress: progress.clone(),
    });

    // Quick add: title and Enter (no date, in the chosen list or in the first one).
    let quick_box = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    quick_box.append(&quick);
    {
        let (v, toasts) = (view.clone(), toasts.clone());
        let add = move |row: &adw::EntryRow| {
            let summary = row.text().trim().to_string();
            if summary.is_empty() {
                return;
            }
            let first = || Some(v.service.task_lists().ok()?.first()?.calendar.id);
            let Some(calendar_id) = v.chosen_list().or_else(first) else {
                toasts.add_toast(adw::Toast::new(tr("There is no calendar that accepts tasks")));
                return;
            };
            let new = NewTask {
                calendar_id,
                summary,
                labels: v.start().labels,
                priority: v.service.settings().tasks.default_priority,
                ..Default::default()
            };
            // Apart: in the `match`, the store would still be locked when drawing the view again.
            let res = v.service.store().add_task(&new);
            match res {
                Ok(_) => {
                    row.set_text("");
                    v.refresh();
                }
                Err(e) => toasts.add_toast(adw::Toast::new(&e.to_string())),
            }
        };
        quick.connect_apply(add.clone());
        quick.connect_entry_activated(add);
    }

    let add = gtk::Button::builder().icon_name("list-add-symbolic").build();
    shortcuts::tooltip(&add, tr("New task with date and details"), Command::New);
    {
        let v = view.clone();
        add.connect_clicked(move |b| {
            let v2 = v.clone();
            crate::task_dialog::present(b, &v.service, None, v.start(), move || v2.refresh());
        });
    }
    {
        let v = view.clone();
        show_closed.connect_toggled(move |_| v.refresh());
    }
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    header.pack_end(&add);
    header.pack_end(&list_menu);
    header.pack_end(&show_closed);
    let sync = {
        let v = view.clone();
        crate::dav_sync::button(service, &toasts, move || v.refresh())
    };
    split.set_sidebar(Some(&crate::task_lists::sidebar(&view, &sync)));
    shortcuts::on(&toasts, move |command| match command {
        Command::New => shortcuts::press(&add),
        Command::Refresh => shortcuts::press(&sync),
        _ => false,
    });
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    body.append(&quick_box);
    body.append(&progress);
    body.append(&board);
    let content = adw::ToolbarView::new();
    content.add_top_bar(&header);
    content.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .child(&adw::Clamp::builder().maximum_size(720).child(&body).build())
            .vexpand(true)
            .build(),
    ));
    split.set_content(Some(
        &adw::NavigationPage::builder().title(tr("Tasks")).child(&content).build(),
    ));
    {
        let v = view.clone();
        content.add_top_bar(&crate::conflicts::banner(service, move || v.refresh()));
    }
    view.refresh();
    // On returning to the view, in case there were changes (API, sync, calendar).
    {
        let v = view.clone();
        content.connect_map(move |_| v.refresh());
        let v = view.clone();
        crate::device_sync::on_change(&content, move || v.refresh());
    }
    toasts.set_child(Some(&split));
    toasts.upcast()
}

/// Notifies about tasks falling due (every minute) and deletes old completed ones if so
/// configured (at startup and every six hours).
pub fn start_reminders(service: &Arc<Service>) {
    let purge = |svc: &Service| match svc.purge_completed_tasks() {
        Ok(0) => {}
        Ok(n) => tracing::info!("deleted {n} old completed tasks"),
        Err(e) => tracing::warn!("could not delete the completed tasks: {e}"),
    };
    purge(service);
    let svc = service.clone();
    let last = Cell::new(Utc::now());
    let minutes = Cell::new(0u32);
    glib::timeout_add_seconds_local(60, move || {
        let now = Utc::now();
        let since = last.replace(now);
        match svc.task_notices(since, now) {
            Ok(list) => list.iter().for_each(notify_due),
            Err(e) => tracing::warn!(error = %e, "could not check the tasks due"),
        }
        minutes.set(minutes.get() + 1);
        if minutes.get() >= 6 * 60 {
            minutes.set(0);
            purge(&svc);
        }
        glib::ControlFlow::Continue
    });
}

fn notify_due(notice: &Notice<Task>) {
    let t = &notice.item;
    let body = Some(t.task.description.as_str()).filter(|d| !d.is_empty());
    let priority = notifications::priority(notice.urgent, NotificationPriority::Normal);
    notifications::show(
        &format!("task-{}", t.id),
        &trf!("Due: {}", t.task.summary),
        body,
        priority,
    );
}
