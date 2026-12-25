// SPDX-License-Identifier: GPL-3.0-or-later
//! Snoozing messages: the menu to choose when they come back, the periodic check and the
//! settings. What the mail view does with it is in `mail_view/snooze.rs`.

use crate::icons::RowIcon;
use crate::run_bg;
use crate::send_later::{preset_icon, when};
use adw::prelude::*;
use chrono::{DateTime, Local, NaiveDate, TimeZone, Utc};
use gtk::glib;
use rustlook_core::config::Config;
use rustlook_core::{MessageSummary, SendLaterPreset};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use rustlook_service::bulk::BulkAction;
use std::rc::Rc;
use std::sync::Arc;

pub const ICON: &str = "alarm-symbolic";

/// Seconds between checks.
const TICK_SECONDS: u32 = 30;

/// Menu to choose when the message comes back. `current` is when it does now, if it is already
/// snoozed. `chosen` receives the new time, or `None` to bring it back now.
pub fn popover(
    service: &Service,
    current: Option<DateTime<Utc>>,
    chosen: impl Fn(Option<DateTime<Utc>>) + 'static,
) -> gtk::Popover {
    let hours = service.settings().send_later;
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    let popover = gtk::Popover::builder().child(&content).build();
    let choose: Rc<dyn Fn(Option<DateTime<Utc>>)> = {
        let p = popover.downgrade();
        Rc::new(move |until| {
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
            chosen(until);
        })
    };
    let item = |icon: &str, text: &str, detail: Option<String>, until: Option<DateTime<Utc>>| {
        let child = crate::icons::content(icon, text);
        if let Some(d) = detail {
            child.append(&gtk::Label::builder().label(d).css_classes(["dim-label"]).build());
        }
        let b = gtk::Button::builder().child(&child).css_classes(["flat"]).build();
        let choose = choose.clone();
        b.connect_clicked(move |_| choose(until));
        content.append(&b);
    };

    let title = match current {
        Some(t) => trf!("Snoozed: back {}", when(t)),
        None => tr("Snooze").into(),
    };
    content.append(&gtk::Label::builder().label(title).css_classes(["heading"]).build());
    if current.is_some() {
        item("edit-undo-symbolic", tr("Bring back now"), None, None);
    }
    for p in SendLaterPreset::ALL {
        let at = p.resolve_local(hours.morning_hour, hours.afternoon_hour);
        item(preset_icon(p), p.label(), Some(when(at)), Some(at));
    }
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    // Any other day.
    let calendar = gtk::Calendar::new();
    let start = current
        .unwrap_or_else(|| SendLaterPreset::TomorrowMorning.resolve_local(hours.morning_hour, 0));
    let start = start.with_timezone(&Local);
    if let Ok(d) = glib::DateTime::from_unix_local(start.timestamp()) {
        calendar.select_day(&d);
    }
    content.append(&calendar);
    let spin = |max: f64, step: f64, value: &str| {
        let s = gtk::SpinButton::with_range(0.0, max, step);
        s.set_wrap(true);
        // Always two digits.
        s.connect_output(|s| {
            s.set_text(&format!("{:02}", s.value() as u32));
            glib::Propagation::Stop
        });
        s.set_value(value.parse().unwrap_or(0.0));
        s
    };
    let hour = spin(23.0, 1.0, &start.format("%H").to_string());
    let minute = spin(59.0, 5.0, &start.format("%M").to_string());
    let time = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).build();
    time.append(&hour);
    time.append(&gtk::Label::new(Some(":")));
    time.append(&minute);
    content.append(&time);
    let accept = gtk::Button::builder()
        .label(tr("Snooze until this day"))
        .css_classes(["suggested-action"])
        .margin_top(4)
        .build();
    content.append(&accept);

    let picked = move || {
        let d = calendar.date();
        let day = NaiveDate::from_ymd_opt(d.year(), d.month() as u32, d.day_of_month() as u32)?;
        let naive = day.and_hms_opt(hour.value() as u32, minute.value() as u32, 0)?;
        // On a clock change, the next time that exists.
        let local = Local.from_local_datetime(&naive).earliest().or_else(|| {
            Local.from_local_datetime(&(naive + chrono::Duration::hours(1))).earliest()
        });
        local.map(|t| t.with_timezone(&Utc))
    };
    accept.connect_clicked(move |_| {
        if let Some(at) = picked() {
            choose(Some(at));
        }
    });
    popover
}

/// Clock in the row of a message that is snoozed (with its time) or that has come back.
pub fn add_mark(top: &gtk::Box, m: &MessageSummary) {
    let text = match (m.snoozed_until, m.returned_at) {
        (Some(t), _) => trf!("Snoozed: back {}", when(t)),
        (None, Some(_)) => tr("It was snoozed and has come back").into(),
        (None, None) => return,
    };
    let icon = gtk::Image::builder().icon_name(ICON).tooltip_text(&text).build();
    icon.add_css_class("accent");
    top.append(&icon);
    if let Some(t) = m.snoozed_until {
        let label = gtk::Label::builder().label(when(t)).css_classes(["accent", "caption"]).build();
        top.append(&label);
    }
}

fn notify(messages: &[MessageSummary]) {
    let Some(app) = gtk::gio::Application::default() else { return };
    let (title, body) = match messages {
        [m] => {
            let from = m.from.as_ref().map(|a| a.name.as_ref().unwrap_or(&a.email).as_str());
            let body = format!("{}: {}", from.unwrap_or_default(), m.subject);
            (tr("A snoozed message is back").to_string(), body)
        }
        _ => {
            let subjects: Vec<&str> = messages.iter().map(|m| m.subject.as_str()).collect();
            (trf!("{n} snoozed messages are back", n = messages.len()), subjects.join("\n"))
        }
    };
    let n = gtk::gio::Notification::new(&title);
    n.set_body(Some(&body));
    n.set_icon(&gtk::gio::ThemedIcon::new(crate::APP_ID));
    n.set_default_action("app.activate");
    app.send_notification(Some("snoozed"), &n);
}

fn run_now(service: &Arc<Service>) {
    let messages = match service.wake_snoozed() {
        Ok(l) if l.is_empty() => return,
        Ok(l) => l,
        Err(e) => return tracing::warn!(error = %e, "could not check the snoozed messages"),
    };
    let conf = service.settings().snooze;
    crate::labels::refresh_mail();
    if conf.notify {
        notify(&messages);
    }
    if !conf.mark_unread {
        return;
    }
    let svc = service.clone();
    let ids: Vec<i64> = messages.iter().map(|m| m.id).collect();
    glib::spawn_future_local(async move {
        let r = run_bg(async move { svc.bulk(&ids, BulkAction::Unread).await }).await;
        match r.map(|r| r.failure()) {
            Ok(None) => {}
            Ok(Some(e)) => tracing::warn!(error = %e, "could not mark as unread"),
            Err(e) => tracing::warn!(error = %e, "could not mark as unread"),
        }
        crate::labels::refresh_mail();
    });
}

/// At startup and every 30 s.
pub fn start_auto(service: &Arc<Service>) {
    run_now(service);
    let svc = service.clone();
    glib::timeout_add_seconds_local(TICK_SECONDS, move || {
        run_now(&svc);
        glib::ControlFlow::Continue
    });
}

/// Preferences → General → Snoozed messages.
pub struct Prefs {
    pub group: adw::PreferencesGroup,
    mark_unread: adw::SwitchRow,
    notify: adw::SwitchRow,
}

impl Prefs {
    pub fn new(c: &Config) -> Self {
        let group = adw::PreferencesGroup::builder()
            .title(tr("Snoozed messages"))
            .description(tr(
                "They come back while Rustlook is open. The “morning” and “afternoon” hours are \
                 those in Sending.",
            ))
            .build();
        let switch = |title: &str, on: bool, icon: &str| {
            let row = adw::SwitchRow::builder().title(title).active(on).build().with_icon(icon);
            group.add(&row);
            row
        };
        let mark_unread = switch(
            tr("Mark as unread when they come back"),
            c.snooze.mark_unread,
            "mail-unread-symbolic",
        );
        let notify = switch(
            tr("Notify when they come back"),
            c.snooze.notify,
            "preferences-system-notifications-symbolic",
        );
        Self { group, mark_unread, notify }
    }

    pub fn apply(&self, c: &mut Config) {
        c.snooze.mark_unread = self.mark_unread.is_active();
        c.snooze.notify = self.notify.is_active();
    }
}
