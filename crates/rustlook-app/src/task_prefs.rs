// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → Tasks: settings of the `[tasks]` section of config.toml.

use crate::icons::RowIcon;
use crate::task_dialog::{PRIORITIES, priority_index};
use adw::prelude::*;
use rustlook_core::config::{Config, TaskSort};
use rustlook_i18n::{msg, tr};

const SORTS: [(&str, TaskSort); 3] = [
    (msg!("By due date"), TaskSort::Due),
    (msg!("By priority"), TaskSort::Priority),
    (msg!("By title"), TaskSort::Title),
];

pub struct TaskPrefs {
    show_completed: adw::SwitchRow,
    show_in_calendar: adw::SwitchRow,
    sort: adw::ComboRow,
    default_priority: adw::ComboRow,
    notify_due: adw::SwitchRow,
    purge_days: adw::SpinRow,
}

impl TaskPrefs {
    pub fn build(dialog: &adw::PreferencesDialog, c: &Config) -> Self {
        let t = &c.tasks;
        let page = adw::PreferencesPage::builder()
            .title(tr("Tasks"))
            .icon_name("object-select-symbolic")
            .build();
        dialog.add(&page);
        let switch = |title: &str, subtitle: &str, active: bool| {
            adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build()
        };
        let combo = |title: &str, items: &[&str], selected: usize| {
            adw::ComboRow::builder()
                .title(title)
                .model(&gtk::StringList::new(items))
                .selected(selected as u32)
                .build()
        };
        let purge_days =
            adw::SpinRow::with_range(0.0, 3650.0, 1.0).with_icon("user-trash-symbolic");
        purge_days.set_title(tr("Delete completed ones after (days)"));
        purge_days.set_subtitle(tr(
            "0: never delete them. They are also deleted from the CalDAV server.",
        ));
        purge_days.set_value(t.purge_completed_days.into());
        let p = Self {
            show_completed: switch(
                tr("Show completed"),
                tr("In the task list, also completed and cancelled ones"),
                t.show_completed,
            )
            .with_icon("object-select-symbolic"),
            show_in_calendar: switch(
                tr("Show in the calendar"),
                tr("Tasks with a due date appear in the agenda and mark their day"),
                t.show_in_calendar,
            )
            .with_icon("x-office-calendar-symbolic"),
            sort: combo(
                tr("Sort"),
                &SORTS.map(|s| tr(s.0)),
                SORTS.iter().position(|s| s.1 == t.sort).unwrap_or(0),
            )
            .with_icon("view-sort-ascending-symbolic"),
            default_priority: combo(
                tr("Priority of new ones"),
                &PRIORITIES.map(|p| tr(p.0)),
                priority_index(t.default_priority),
            )
            .with_icon("emblem-important-symbolic"),
            notify_due: switch(tr("Notify when a task is due"), "", t.notify_due)
                .with_icon("preferences-system-notifications-symbolic"),
            purge_days,
        };
        let list = adw::PreferencesGroup::builder().title(tr("List")).build();
        list.add(&p.show_completed);
        list.add(&p.sort);
        list.add(&p.default_priority);
        page.add(&list);
        let more = adw::PreferencesGroup::builder()
            .title(tr("Calendar, notifications and clean-up"))
            .description(tr(
                "Tasks are stored in calendars and synced over CalDAV. Google and Microsoft \
                    do not support tasks in the calendar: those stay on this computer.",
            ))
            .build();
        more.add(&p.show_in_calendar);
        more.add(&p.notify_due);
        more.add(&p.purge_days);
        page.add(&more);
        p
    }

    pub fn apply(&self, c: &mut Config) {
        let t = &mut c.tasks;
        t.show_completed = self.show_completed.is_active();
        t.show_in_calendar = self.show_in_calendar.is_active();
        t.sort = SORTS[self.sort.selected() as usize].1;
        // If untouched, the value is kept (e.g. a 3 written by hand).
        let i = self.default_priority.selected() as usize;
        if i != priority_index(t.default_priority) {
            t.default_priority = PRIORITIES[i].1;
        }
        t.notify_due = self.notify_due.is_active();
        t.purge_completed_days = self.purge_days.value() as u32;
    }
}
