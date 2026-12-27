// SPDX-License-Identifier: GPL-3.0-or-later
//! Notices before each event: periodic check, choice in the event dialog and Preferences >
//! General > Event notices.

use crate::icons::RowIcon;
use crate::run_bg;
use adw::prelude::*;
use chrono::Utc;
use gtk::glib;
use rustlook_core::config::{CalendarConfig, Config};
use rustlook_core::{MAX_REMINDER_MINUTES, Occurrence, Reminder};
use rustlook_i18n::{msg, tr, trf};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// Seconds between checks.
const TICK_SECONDS: u32 = 20;

// ---------------------------------------------------------------------------
// Periodic check
// ---------------------------------------------------------------------------

thread_local! {
    static STARTED: Cell<bool> = const { Cell::new(false) };
    static RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// At startup and every few seconds. Calling it again does nothing.
pub fn start(service: &Arc<Service>) {
    if STARTED.replace(true) {
        return;
    }
    if let Err(e) = service.purge_shown_reminders() {
        tracing::warn!(error = %e, "could not forget the old event notices");
    }
    check(service);
    let svc = service.clone();
    glib::timeout_add_seconds_local(TICK_SECONDS, move || {
        check(&svc);
        glib::ControlFlow::Continue
    });
}

fn check(service: &Arc<Service>) {
    if RUNNING.replace(true) {
        return;
    }
    let svc = service.clone();
    glib::spawn_future_local(async move {
        let due = run_bg(async move { svc.take_due_reminders(Utc::now()) }).await;
        RUNNING.set(false);
        match due {
            Ok(list) => list.iter().for_each(notify),
            Err(e) => tracing::warn!(error = %e, "could not check the event notices"),
        }
    });
}

fn notify(o: &Occurrence) {
    let Some(app) = gtk::gio::Application::default() else { return };
    let e = &o.event.event;
    let when = if e.all_day {
        crate::calendar_view::day_label(o.start.date_naive())
    } else {
        crate::send_later::when(o.start)
    };
    let body = match e.location.trim() {
        "" => when,
        place => format!("{when} · {place}"),
    };
    let n = gtk::gio::Notification::new(&e.summary);
    n.set_body(Some(&body));
    n.set_icon(&gtk::gio::ThemedIcon::new(crate::APP_ID));
    n.set_priority(gtk::gio::NotificationPriority::High);
    n.set_default_action("app.activate");
    app.send_notification(Some(&format!("event-{}", o.event.id)), &n);
}

// ---------------------------------------------------------------------------
// Event dialog
// ---------------------------------------------------------------------------

const TIMED: [(&str, Reminder); 12] = [
    (msg!("Default notice"), Reminder::Default),
    (msg!("Do not notify"), Reminder::None),
    (msg!("At the start"), Reminder::Minutes(0)),
    (msg!("5 minutes before"), Reminder::Minutes(5)),
    (msg!("10 minutes before"), Reminder::Minutes(10)),
    (msg!("15 minutes before"), Reminder::Minutes(15)),
    (msg!("30 minutes before"), Reminder::Minutes(30)),
    (msg!("1 hour before"), Reminder::Minutes(60)),
    (msg!("2 hours before"), Reminder::Minutes(120)),
    (msg!("1 day before"), Reminder::Minutes(24 * 60)),
    (msg!("2 days before"), Reminder::Minutes(2 * 24 * 60)),
    (msg!("1 week before"), Reminder::Minutes(7 * 24 * 60)),
];

/// All-day events start at 00:00.
const ALL_DAY: [(&str, Reminder); 6] = [
    (msg!("Default notice"), Reminder::Default),
    (msg!("Do not notify"), Reminder::None),
    (msg!("On the day at 9:00"), Reminder::Minutes(-9 * 60)),
    (msg!("The day before at 9:00"), Reminder::Minutes(15 * 60)),
    (msg!("2 days before at 9:00"), Reminder::Minutes((24 + 15) * 60)),
    (msg!("1 week before at 9:00"), Reminder::Minutes((6 * 24 + 15) * 60)),
];

/// Choices for an event, with `current` added if it is not one of the usual ones.
fn choices(all_day: bool, current: Reminder) -> Vec<(String, Reminder)> {
    let usual: &[(&'static str, Reminder)] = if all_day { &ALL_DAY } else { &TIMED };
    let mut v: Vec<_> = usual.iter().map(|(name, r)| (tr(name).to_string(), *r)).collect();
    if let Reminder::Minutes(m) = current
        && !v.iter().any(|(_, r)| *r == current)
    {
        let n = m.unsigned_abs();
        let name = if m >= 0 {
            trf!("{n} minutes before", n = n)
        } else {
            trf!("{n} minutes after the start", n = n)
        };
        v.push((name, current));
    }
    v
}

/// Name of a notice, as in the event dialog.
pub fn name(all_day: bool, r: Reminder) -> String {
    let list = choices(all_day, r);
    list.into_iter().find(|(_, x)| *x == r).map(|(n, _)| n).unwrap_or_default()
}

/// "Notice" row of the event dialog.
#[derive(Clone)]
pub struct Picker {
    pub row: adw::ComboRow,
    choices: Rc<RefCell<Vec<(String, Reminder)>>>,
}

impl Picker {
    /// The choices follow the "All day" switch.
    pub fn new(all_day: &adw::SwitchRow, current: Reminder) -> Self {
        let p = Self {
            row: adw::ComboRow::builder().title(tr("Notice")).build(),
            choices: Rc::default(),
        };
        p.fill(all_day.is_active(), current);
        let p2 = p.clone();
        all_day.connect_active_notify(move |s| {
            // "15 minutes before" means nothing on an all-day event, nor the other way round.
            let keep = match p2.selected() {
                Reminder::Minutes(_) => Reminder::Default,
                r => r,
            };
            p2.fill(s.is_active(), keep);
        });
        p
    }

    fn fill(&self, all_day: bool, current: Reminder) {
        let list = choices(all_day, current);
        let names: Vec<&str> = list.iter().map(|(n, _)| n.as_str()).collect();
        self.row.set_model(Some(&gtk::StringList::new(&names)));
        let i = list.iter().position(|(_, r)| *r == current).unwrap_or(0);
        self.row.set_selected(i as u32);
        *self.choices.borrow_mut() = list;
    }

    pub fn selected(&self) -> Reminder {
        self.choices.borrow().get(self.row.selected() as usize).map(|c| c.1).unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// Preferences
// ---------------------------------------------------------------------------

pub struct Prefs {
    pub group: adw::PreferencesGroup,
    enabled: adw::SwitchRow,
    default: adw::SwitchRow,
    minutes: adw::SpinRow,
    hour: adw::SpinRow,
}

impl Prefs {
    pub fn new(c: &CalendarConfig) -> Self {
        let switch = |title: &str, subtitle: &str, on: bool| {
            adw::SwitchRow::builder().title(title).subtitle(subtitle).active(on).build()
        };
        let spin = |title: &str, subtitle: &str, max: f64, value: u32| {
            let row = adw::SpinRow::with_range(0.0, max, 1.0);
            row.set_title(title);
            row.set_subtitle(subtitle);
            row.set_value(f64::from(value));
            row
        };
        let p = Self {
            group: adw::PreferencesGroup::builder().title(tr("Event notices")).build(),
            enabled: switch(
                tr("Notify before events"),
                tr("Desktop notification, while Rustlook is open"),
                c.reminders,
            )
            .with_icon("preferences-system-notifications-symbolic"),
            default: switch(
                tr("Default notice"),
                tr("For events that do not have their own"),
                c.default_reminder,
            )
            .with_icon("alarm-symbolic"),
            minutes: spin(
                tr("Minutes before"),
                tr("0: at the start"),
                f64::from(MAX_REMINDER_MINUTES),
                c.reminder_minutes,
            )
            .with_icon("document-open-recent-symbolic"),
            hour: spin(
                tr("Hour for all-day events"),
                tr("On the day itself"),
                23.0,
                c.all_day_reminder_hour,
            )
            .with_icon("x-office-calendar-symbolic"),
        };
        p.group.add(&p.enabled);
        p.group.add(&p.default);
        p.group.add(&p.minutes);
        p.group.add(&p.hour);
        let update = {
            let (enabled, default) = (p.enabled.clone(), p.default.clone());
            let (minutes, hour) = (p.minutes.clone(), p.hour.clone());
            move || {
                let on = enabled.is_active();
                default.set_sensitive(on);
                minutes.set_sensitive(on && default.is_active());
                hour.set_sensitive(on && default.is_active());
            }
        };
        update();
        let u = update.clone();
        p.enabled.connect_active_notify(move |_| u());
        p.default.connect_active_notify(move |_| update());
        p
    }

    pub fn apply(&self, c: &mut Config) {
        c.calendar.reminders = self.enabled.is_active();
        c.calendar.default_reminder = self.default.is_active();
        c.calendar.reminder_minutes = self.minutes.value() as u32;
        c.calendar.all_day_reminder_hour = self.hour.value() as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusual_notices_are_kept() {
        assert_eq!(choices(false, Reminder::Minutes(15)).len(), TIMED.len());
        let v = choices(false, Reminder::Minutes(45));
        assert_eq!(v.last().unwrap().1, Reminder::Minutes(45));
        assert_eq!(choices(true, Reminder::Minutes(-540)).len(), ALL_DAY.len());
        assert_eq!(choices(true, Reminder::Minutes(-600)).len(), ALL_DAY.len() + 1);
    }
}
