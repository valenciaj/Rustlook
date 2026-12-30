// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialog to create or edit a task.

use crate::dialogs::confirm;
use crate::icons::RowIcon;
use crate::task_relations::Relations;
use adw::prelude::*;
use chrono::{Local, NaiveDate, NaiveTime, TimeZone};
use rustlook_core::{NewTask, Task, TaskState, TaskStatus};
use rustlook_i18n::{msg, tr, trf};
use rustlook_service::Service;
use std::sync::Arc;

/// Priorities offered (label, iCalendar value).
pub const PRIORITIES: [(&str, u8); 4] =
    [(msg!("No priority"), 0), (msg!("High"), 1), (msg!("Medium"), 5), (msg!("Low"), 9)];

const STATUSES: [(&str, TaskStatus); 4] = [
    (msg!("Pending"), TaskStatus::NeedsAction),
    (msg!("In progress"), TaskStatus::InProcess),
    (msg!("Done"), TaskStatus::Completed),
    (msg!("Cancelled"), TaskStatus::Cancelled),
];

pub fn status_name(s: TaskStatus) -> &'static str {
    STATUSES.iter().find(|x| x.1 == s).map(|x| tr(x.0)).unwrap_or_default()
}

/// Position in [`PRIORITIES`] of an iCalendar priority (1-4 high, 5 medium, 6-9 low).
pub fn priority_index(p: u8) -> usize {
    match p {
        0 => 0,
        1..=4 => 1,
        5 => 2,
        _ => 3,
    }
}

/// "2 of 5 subtasks · 40 %".
pub fn progress_text(s: &TaskState) -> String {
    trf!("{} of {} subtasks · {} %", s.subtasks_done, s.subtasks, s.progress)
}

/// What a new task starts with.
#[derive(Debug, Clone, Default)]
pub struct Start {
    pub due: Option<NaiveDate>,
    pub list: Option<i64>,
    /// UID of the task it is a subtask of.
    pub parent_uid: Option<String>,
    pub labels: Vec<String>,
}

/// Opens the dialog. `existing` = edit; otherwise, creates one from `start`.
/// `on_saved` is called after saving or deleting.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    existing: Option<Task>,
    start: Start,
    on_saved: impl Fn() + 'static,
) {
    let Start { due, list, parent_uid, labels } = start;
    let calendars: Vec<_> = service
        .store()
        .calendars()
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.tasks || existing.as_ref().is_some_and(|t| t.task.calendar_id == c.id))
        .collect();
    let page = adw::PreferencesPage::new();
    let main = adw::PreferencesGroup::new();
    let title = adw::EntryRow::builder().title(tr("Title")).build();
    let calendar = adw::ComboRow::builder()
        .title(tr("Group"))
        .model(&gtk::StringList::new(
            &calendars.iter().map(|c| c.calendar.name.as_str()).collect::<Vec<_>>(),
        ))
        .visible(calendars.len() > 1)
        .build()
        .with_icon("view-list-symbolic");
    let priority = adw::ComboRow::builder()
        .title(tr("Priority"))
        .model(&gtk::StringList::new(&PRIORITIES.map(|p| tr(p.0))))
        .build();
    let status = adw::ComboRow::builder()
        .title(tr("Status"))
        .model(&gtk::StringList::new(&STATUSES.map(|s| tr(s.0))))
        .build();
    let percent = adw::SpinRow::with_range(0.0, 100.0, 10.0);
    percent.set_title(tr("Done (%)"));
    // With subtasks, they are the ones that count.
    let state = existing.as_ref().map(|t| t.state.clone()).unwrap_or_default();
    percent.set_visible(state.subtasks == 0);
    let progress = adw::ActionRow::builder()
        .title(tr("Progress"))
        .subtitle(progress_text(&state))
        .visible(state.subtasks > 0)
        .build();
    for w in [
        title.upcast_ref::<gtk::Widget>(),
        calendar.upcast_ref(),
        priority.upcast_ref(),
        status.upcast_ref(),
        percent.upcast_ref(),
        progress.upcast_ref(),
    ] {
        main.add(w);
    }
    page.add(&main);

    let relations = Relations::new(service, existing.as_ref(), parent_uid, labels);
    let group = adw::PreferencesGroup::new();
    for w in relations.rows() {
        group.add(w);
    }
    page.add(&group);

    let when = adw::PreferencesGroup::builder().title(tr("Due date")).build();
    let has_due = adw::SwitchRow::builder().title(tr("With due date")).build();
    let date = adw::EntryRow::builder().title(tr("Day (YYYY-MM-DD)")).build();
    let all_day = adw::SwitchRow::builder().title(tr("No time")).active(true).build();
    let time = adw::EntryRow::builder().title(tr("Time (HH:MM)")).text("09:00").build();
    for w in [
        has_due.upcast_ref::<gtk::Widget>(),
        date.upcast_ref(),
        all_day.upcast_ref(),
        time.upcast_ref(),
    ] {
        when.add(w);
    }
    page.add(&when);
    has_due.bind_property("active", &date, "visible").sync_create().build();
    has_due.bind_property("active", &all_day, "visible").sync_create().build();
    {
        let (t, d) = (time.clone(), has_due.clone());
        let sync = move |a: &adw::SwitchRow| t.set_visible(d.is_active() && !a.is_active());
        sync(&all_day);
        all_day.connect_active_notify(sync.clone());
        let a = all_day.clone();
        has_due.connect_active_notify(move |_| sync(&a));
    }
    // Completed → 100 %; going below 100 % it is no longer completed.
    {
        let p = percent.clone();
        status.connect_selected_notify(move |s| {
            if STATUSES[s.selected() as usize].1 == TaskStatus::Completed {
                p.set_value(100.0);
            }
        });
    }

    let notes = adw::PreferencesGroup::builder().title(tr("Notes")).build();
    let buffer = gtk::TextBuffer::new(None);
    notes.add(
        &gtk::TextView::builder()
            .buffer(&buffer)
            .wrap_mode(gtk::WrapMode::WordChar)
            .height_request(80)
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(8)
            .right_margin(8)
            .css_classes(["card"])
            .build(),
    );
    page.add(&notes);

    // Initial values.
    match &existing {
        Some(t) => {
            let t = &t.task;
            title.set_text(&t.summary);
            buffer.set_text(&t.description);
            priority.set_selected(priority_index(t.priority) as u32);
            let s = STATUSES.iter().position(|s| s.1 == t.status).unwrap_or(0);
            status.set_selected(s as u32);
            percent.set_value(t.percent.into());
            if let Some(d) = t.due {
                has_due.set_active(true);
                all_day.set_active(t.all_day);
                if t.all_day {
                    date.set_text(&d.date_naive().to_string());
                } else {
                    let l = d.with_timezone(&Local);
                    date.set_text(&l.date_naive().to_string());
                    time.set_text(&l.format("%H:%M").to_string());
                }
            }
            if let Some(i) = calendars.iter().position(|c| c.id == t.calendar_id) {
                calendar.set_selected(i as u32);
            }
        }
        None => {
            if let Some(i) = calendars.iter().position(|c| Some(c.id) == list) {
                calendar.set_selected(i as u32);
            }
            let p = service.settings().tasks.default_priority;
            priority.set_selected(priority_index(p) as u32);
            has_due.set_active(due.is_some());
            date.set_text(&due.unwrap_or_else(|| Local::now().date_naive()).to_string());
        }
    }

    let ids: Vec<i64> = calendars.iter().map(|c| c.id).collect();
    let show_list = {
        let relations = relations.clone();
        move |row: &adw::ComboRow| {
            if let Some(id) = ids.get(row.selected() as usize) {
                relations.show_list(*id);
            }
        }
    };
    show_list(&calendar);
    calendar.connect_selected_notify(show_list);

    let error = gtk::Label::builder()
        .wrap(true)
        .css_classes(["error"])
        .visible(false)
        .margin_bottom(12)
        .build();
    let save = gtk::Button::builder()
        .label(if existing.is_some() { tr("Save") } else { tr("Create") })
        .css_classes(["suggested-action"])
        .build();
    let header = adw::HeaderBar::new();
    header.pack_end(&save);
    let delete = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(tr("Delete task"))
        .visible(existing.is_some())
        .css_classes(["destructive-action"])
        .build();
    header.pack_start(&delete);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&page);
    content.append(&error);
    page.set_vexpand(true);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&content));
    let dialog = adw::Dialog::builder()
        .title(if existing.is_some() { tr("Edit task") } else { tr("New task") })
        .content_width(460)
        .content_height(640)
        .child(&view)
        .build();

    let on_saved = std::rc::Rc::new(on_saved);
    {
        let (svc, d, on_saved) = (service.clone(), dialog.clone(), on_saved.clone());
        let id = existing.as_ref().map(|t| t.id);
        let run = move || {
            if let Some(id) = id {
                let _ = svc.store().delete_task(id);
            }
            d.close();
            on_saved();
        };
        let subtasks = state.subtasks > 0;
        delete.connect_clicked(move |b| {
            if subtasks {
                let body = tr("Its subtasks will be deleted too.");
                confirm(b, tr("Delete the task?"), body, tr("Delete"), run.clone());
            } else {
                run();
            }
        });
    }
    let focus = title.clone();
    let (svc, d) = (service.clone(), dialog.clone());
    let old = existing.as_ref().map(|t| t.task.clone()).unwrap_or_default();
    save.connect_clicked(move |_| {
        let fail = |m: &str| {
            error.set_label(m);
            error.set_visible(true);
        };
        let due = if has_due.is_active() {
            let Ok(day) = date.text().trim().parse::<NaiveDate>() else {
                return fail(tr("The day must be YYYY-MM-DD."));
            };
            if all_day.is_active() {
                Some(day.and_time(NaiveTime::MIN).and_utc())
            } else {
                let Ok(t) = NaiveTime::parse_from_str(time.text().trim(), "%H:%M") else {
                    return fail(tr("The time must be HH:MM."));
                };
                let naive = day.and_time(t);
                Some(
                    Local
                        .from_local_datetime(&naive)
                        .earliest()
                        .map(|d| d.to_utc())
                        .unwrap_or_else(|| naive.and_utc()),
                )
            }
        } else {
            None
        };
        let Some(cal) = calendars.get(calendar.selected() as usize) else {
            return fail(tr("There is no calendar that accepts tasks."));
        };
        let mut st = STATUSES[status.selected() as usize].1;
        let pct = percent.value() as u8;
        // Going below 100 % reopens a completed task.
        if st == TaskStatus::Completed && pct < 100 {
            st = TaskStatus::InProcess;
        }
        let mut new = NewTask {
            calendar_id: cal.id,
            summary: title.text().trim().to_string(),
            description: buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string(),
            due,
            all_day: due.is_some() && all_day.is_active(),
            // If untouched, it is kept as is (e.g. a 3 from another program).
            priority: match priority.selected() as usize {
                i if i == priority_index(old.priority) && existing.is_some() => old.priority,
                i => PRIORITIES[i].1,
            },
            status: st,
            percent: pct,
            completed: if st == old.status { old.completed } else { None },
            ..old.clone()
        };
        relations.apply(&mut new);
        let res = match existing.as_ref() {
            Some(t) => svc.store().save_task_form(t.id, &t.task, &new).map(|_| ()),
            None => svc.store().add_task(&new).map(|_| ()),
        };
        match res {
            Ok(()) => {
                d.close();
                on_saved();
            }
            Err(e) => fail(&e.to_string()),
        }
    });
    dialog.present(Some(parent));
    // Do not let the focus start on "Delete" (Enter would delete it).
    dialog.set_focus(Some(&focus));
}
