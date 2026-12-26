// SPDX-License-Identifier: GPL-3.0-or-later
//! Send later, undo send and follow-up reminders: composer options, "Scheduled and follow-up"
//! window, periodic check and Preferences → Sending.

use crate::icons::RowIcon;
use crate::run_bg;
use adw::prelude::*;
use chrono::{DateTime, Local, TimeZone, Utc};
use gtk::glib;
use rustlook_core::config::Config;
use rustlook_core::{FollowUp, FollowUpStatus, ScheduleStatus, ScheduledMessage, SendLaterPreset};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// Seconds between checks of scheduled messages and follow-ups.
const TICK_SECONDS: u32 = 30;

/// Short local date and time: "today at 16:00", "tomorrow at 08:00", "on Mon 21/12 at 08:00".
pub fn when(d: DateTime<Utc>) -> String {
    let l = d.with_timezone(&Local);
    let today = Local::now().date_naive();
    let day = l.date_naive();
    let time = l.format("%H:%M");
    if day == today {
        trf!("today at {time}", time = time)
    } else if day == today.succ_opt().unwrap_or(today) {
        trf!("tomorrow at {time}", time = time)
    } else {
        let wd = [tr("Mon"), tr("Tue"), tr("Wed"), tr("Thu"), tr("Fri"), tr("Sat"), tr("Sun")]
            [l.format("%u").to_string().parse::<usize>().unwrap_or(1) - 1];
        trf!("on {wd} {} at {time}", wd = wd, time = time, l.format("%d/%m"))
    }
}

fn names(list: &[rustlook_core::Address]) -> String {
    list.iter()
        .map(|a| a.name.clone().unwrap_or_else(|| a.email.clone()))
        .collect::<Vec<_>>()
        .join(", ")
}

// ---------------------------------------------------------------------------
// Composer
// ---------------------------------------------------------------------------

/// The composer's sending options: clock button in the bar.
pub struct ComposeOptions {
    pub button: gtk::MenuButton,
    later: gtk::Switch,
    calendar: gtk::Calendar,
    hour: gtk::SpinButton,
    minute: gtk::SpinButton,
    follow: gtk::Switch,
    /// Ask for a read receipt.
    pub receipt: gtk::Switch,
    days: gtk::SpinButton,
    /// Notified when something changes (to swap "Send" for "Schedule").
    on_change: RefCell<Option<Box<dyn Fn()>>>,
}

impl ComposeOptions {
    /// `receipt`: whether the message already asks for a read receipt.
    pub fn build(service: &Service, receipt: bool) -> Rc<Self> {
        let conf = service.settings();
        let later = gtk::Switch::builder().valign(gtk::Align::Center).build();
        let calendar = gtk::Calendar::new();
        let hour = gtk::SpinButton::with_range(0.0, 23.0, 1.0);
        let minute = gtk::SpinButton::with_range(0.0, 55.0, 5.0);
        for s in [&hour, &minute] {
            s.set_orientation(gtk::Orientation::Vertical);
            s.set_wrap(true);
            // Always two digits.
            s.connect_output(|s| {
                s.set_text(&format!("{:02}", s.value() as u32));
                glib::Propagation::Stop
            });
        }
        let follow = gtk::Switch::builder().valign(gtk::Align::Center).build();
        let receipt = gtk::Switch::builder().valign(gtk::Align::Center).active(receipt).build();
        let days = gtk::SpinButton::with_range(1.0, 365.0, 1.0);
        days.set_value(f64::from(conf.follow_up.default_days));
        days.set_valign(gtk::Align::Center);

        let button = gtk::MenuButton::builder().icon_name("alarm-symbolic").build();
        let this = Rc::new(Self {
            button,
            later,
            calendar,
            hour,
            minute,
            follow,
            receipt,
            days,
            on_change: RefCell::new(None),
        });
        this.set_time(
            SendLaterPreset::TomorrowMorning
                .resolve_local(conf.send_later.morning_hour, conf.send_later.afternoon_hour),
        );

        // ---- Popover contents ----
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .width_request(300)
            .build();
        let title_row = |icon: &str, text: &str, sw: &gtk::Switch| {
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            b.append(&gtk::Image::from_icon_name(icon));
            b.append(
                &gtk::Label::builder()
                    .label(text)
                    .xalign(0.0)
                    .hexpand(true)
                    .css_classes(["heading"])
                    .build(),
            );
            b.append(sw);
            b
        };
        content.append(&title_row("alarm-symbolic", tr("Send later"), &this.later));
        let presets = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .max_children_per_line(2)
            .min_children_per_line(2)
            .homogeneous(true)
            .column_spacing(4)
            .row_spacing(4)
            .build();
        for p in SendLaterPreset::ALL {
            let at = p.resolve_local(conf.send_later.morning_hour, conf.send_later.afternoon_hour);
            let b = gtk::Button::builder()
                .child(&crate::icons::content(preset_icon(p), p.label()))
                .tooltip_text(when(at))
                .css_classes(["flat"])
                .build();
            let (t, sl) = (this.clone(), conf.send_later.clone());
            b.connect_clicked(move |_| {
                t.set_time(p.resolve_local(sl.morning_hour, sl.afternoon_hour));
                t.later.set_active(true);
            });
            presets.insert(&b, -1);
        }
        content.append(&presets);
        content.append(&this.calendar);
        let time = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).build();
        time.append(&gtk::Label::new(Some(tr("Time"))));
        time.append(&this.hour);
        time.append(&gtk::Label::new(Some(":")));
        time.append(&this.minute);
        content.append(&time);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&title_row(
            "mail-replied-symbolic",
            tr("Remind me if nobody replies"),
            &this.follow,
        ));
        let days_row = gtk::Box::builder().spacing(8).build();
        days_row.append(&gtk::Label::builder().label(tr("After")).xalign(0.0).build());
        days_row.append(&this.days);
        days_row
            .append(&gtk::Label::builder().label(tr("days without a reply")).xalign(0.0).build());
        content.append(&days_row);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&title_row(
            "mail-read-symbolic",
            tr("Ask for a read receipt"),
            &this.receipt,
        ));
        let popover = gtk::Popover::builder().child(&content).build();
        this.button.set_popover(Some(&popover));

        // Changing the date or time enables "later".
        let activate = {
            let t = Rc::downgrade(&this);
            move || {
                if let Some(t) = t.upgrade() {
                    t.later.set_active(true);
                }
            }
        };
        {
            let a = activate.clone();
            this.calendar.connect_day_selected(move |_| a());
        }
        for s in [&this.hour, &this.minute] {
            let a = activate.clone();
            s.connect_value_changed(move |_| a());
        }
        {
            let t = Rc::downgrade(&this);
            this.days.connect_value_changed(move |_| {
                if let Some(t) = t.upgrade() {
                    t.follow.set_active(true);
                }
            });
        }
        for sw in [&this.later, &this.follow, &this.receipt] {
            let t = Rc::downgrade(&this);
            sw.connect_active_notify(move |_| {
                if let Some(t) = t.upgrade() {
                    t.refresh();
                }
            });
        }
        // set_time has enabled "later": it starts switched off.
        this.later.set_active(false);
        this.refresh();
        this
    }

    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        *self.on_change.borrow_mut() = Some(Box::new(f));
    }

    fn refresh(&self) {
        let receipt = self.receipt.is_active();
        let on = self.later.is_active() || self.follow.is_active() || receipt;
        if on {
            self.button.add_css_class("accent");
        } else {
            self.button.remove_css_class("accent");
        }
        let mut tip = match (self.send_at(), self.follow_up_days()) {
            (Some(at), Some(d)) => {
                trf!("Will be sent {} · reminder after {d} days", d = d, when(at))
            }
            (Some(at), None) => trf!("Will be sent {}", when(at)),
            (None, Some(d)) => trf!("Reminder if nobody replies in {d} days", d = d),
            (None, None) if receipt => String::new(),
            (None, None) => tr("Send later, follow-up and read receipt").into(),
        };
        if receipt {
            tip = [tip.as_str(), tr("Asks for a read receipt")]
                .into_iter()
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
        }
        self.button.set_tooltip_text(Some(&tip));
        if let Some(f) = &*self.on_change.borrow() {
            f();
        }
    }

    fn set_time(&self, at: DateTime<Utc>) {
        let l = at.with_timezone(&Local);
        if let Ok(d) = glib::DateTime::from_local(
            l.format("%Y").to_string().parse().unwrap_or(2026),
            l.format("%m").to_string().parse().unwrap_or(1),
            l.format("%d").to_string().parse().unwrap_or(1),
            0,
            0,
            0.0,
        ) {
            self.calendar.select_day(&d);
        }
        self.hour.set_value(l.format("%H").to_string().parse().unwrap_or(8.0));
        let m: f64 = l.format("%M").to_string().parse().unwrap_or(0.0);
        self.minute.set_value((m / 5.0).round() * 5.0);
    }

    /// Chosen time, if "Send later" is on.
    pub fn send_at(&self) -> Option<DateTime<Utc>> {
        if !self.later.is_active() {
            return None;
        }
        let d = self.calendar.date();
        let naive =
            chrono::NaiveDate::from_ymd_opt(d.year(), d.month() as u32, d.day_of_month() as u32)?
                .and_hms_opt(self.hour.value() as u32, self.minute.value() as u32, 0)?;
        Local.from_local_datetime(&naive).earliest().map(|t| t.with_timezone(&Utc))
    }

    pub fn follow_up_days(&self) -> Option<u32> {
        self.follow.is_active().then(|| self.days.value() as u32)
    }
}

// ---------------------------------------------------------------------------
// Periodic check
// ---------------------------------------------------------------------------

fn notify(id: &str, title: &str, body: &str) {
    let Some(app) = gtk::gio::Application::default() else { return };
    let n = gtk::gio::Notification::new(title);
    n.set_body(Some(body));
    n.set_icon(&gtk::gio::ThemedIcon::new(crate::APP_ID));
    n.set_default_action("app.scheduled");
    app.send_notification(Some(id), &n);
}

thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// Sends what is due and reviews the follow-ups (one run at a time).
pub fn run_now(service: &Arc<Service>) {
    if RUNNING.with(|r| r.replace(true)) {
        return;
    }
    let svc = service.clone();
    glib::spawn_future_local(async move {
        let s2 = svc.clone();
        let (sent, due) = run_bg(async move {
            let sent = s2.send_due_scheduled().await;
            let due = s2.check_follow_ups().await;
            (sent, due)
        })
        .await;
        RUNNING.with(|r| r.set(false));
        let conf = svc.settings();
        let mut changed = false;
        match sent {
            Ok(list) => {
                for o in list {
                    changed = true;
                    match &o.result {
                        Ok(_) if conf.send_later.notify && !o.undo_delay => notify(
                            &format!("scheduled-{}", o.id),
                            tr("Scheduled message sent"),
                            &o.subject,
                        ),
                        Ok(_) => {}
                        // Failures are always notified: otherwise the message would silently stay
                        // unsent.
                        Err(e) if o.gave_up => notify(
                            &format!("scheduled-{}", o.id),
                            tr("Could not send a scheduled message"),
                            &format!("{}: {e}", o.subject),
                        ),
                        Err(_) => {}
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "could not check the scheduled messages"),
        }
        match due {
            Ok(list) => {
                for f in list {
                    changed = true;
                    if conf.follow_up.notify {
                        notify(
                            &format!("follow-up-{}", f.id),
                            tr("No reply"),
                            &format!("{} · {}", f.subject, names(&f.recipients)),
                        );
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "could not check the follow-ups"),
        }
        if changed {
            crate::labels::refresh_mail();
            LIST_REFRESH.with(|r| {
                if let Some(f) = r.borrow().as_ref() {
                    f();
                }
            });
        }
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

/// After a message held back for undo: checks exactly when it is due.
pub fn run_after(service: &Arc<Service>, seconds: u32) {
    let svc = service.clone();
    glib::timeout_add_seconds_local_once(seconds + 1, move || run_now(&svc));
}

// ---------------------------------------------------------------------------
// "Scheduled and follow-up" window
// ---------------------------------------------------------------------------

type Refresh = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

thread_local! {
    /// Reloads the open window (if any) after a send or a notice.
    static LIST_REFRESH: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
}

pub fn present_list(parent: &impl IsA<gtk::Widget>, service: &Arc<Service>) {
    let parent: gtk::Widget = parent.as_ref().clone();
    let page = adw::PreferencesPage::new();
    let scheduled = adw::PreferencesGroup::builder()
        .title(tr("Scheduled"))
        .description(tr("Sent while Rustlook is open; if it was closed, when you open it."))
        .build();
    let follow = adw::PreferencesGroup::builder()
        .title(tr("Awaiting reply"))
        .description(tr("They go away by themselves when the reply arrives."))
        .build();
    page.add(&scheduled);
    page.add(&follow);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&page));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&toasts));
    let dialog = adw::Dialog::builder()
        .title(tr("Scheduled and follow-up"))
        .content_width(560)
        .content_height(560)
        .child(&view)
        .build();

    let rows: Rc<RefCell<Vec<gtk::Widget>>> = Rc::default();
    let refresh: Refresh = Rc::default();
    let do_refresh: Rc<dyn Fn()> = {
        let (svc, sg, fg, rows, toasts, refresh, d, parent) = (
            service.clone(),
            scheduled.clone(),
            follow.clone(),
            rows.clone(),
            toasts.clone(),
            refresh.clone(),
            dialog.clone(),
            parent.clone(),
        );
        Rc::new(move || {
            for w in rows.borrow_mut().drain(..) {
                sg.remove(&w);
                fg.remove(&w);
            }
            let again = refresh.borrow().clone().unwrap_or_else(|| Rc::new(|| {}));
            let list = svc.scheduled_messages().unwrap_or_default();
            if list.is_empty() {
                let r = adw::ActionRow::builder().title(tr("Nothing scheduled")).build();
                sg.add(&r);
                rows.borrow_mut().push(r.upcast());
            }
            for s in list {
                let r = scheduled_row(&s, &svc, &toasts, &d, &parent, again.clone());
                sg.add(&r);
                rows.borrow_mut().push(r.upcast());
            }
            let list = svc.follow_ups(true).unwrap_or_default();
            if list.is_empty() {
                let r = adw::ActionRow::builder().title(tr("Nothing pending")).build();
                fg.add(&r);
                rows.borrow_mut().push(r.upcast());
            }
            for f in list {
                let r = follow_row(&f, &svc, &toasts, again.clone());
                fg.add(&r);
                rows.borrow_mut().push(r.upcast());
            }
        })
    };
    *refresh.borrow_mut() = Some(do_refresh.clone());
    do_refresh();
    LIST_REFRESH.with(|r| *r.borrow_mut() = Some(do_refresh.clone()));
    dialog.connect_closed(move |_| {
        LIST_REFRESH.with(|r| r.borrow_mut().take());
        // Breaks the close → refresh → close cycle.
        refresh.borrow_mut().take();
    });
    dialog.present(Some(&parent));
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build()
}

fn scheduled_row(
    s: &ScheduledMessage,
    service: &Arc<Service>,
    toasts: &adw::ToastOverlay,
    dialog: &adw::Dialog,
    parent: &gtk::Widget,
    refresh: Rc<dyn Fn()>,
) -> adw::ActionRow {
    let subject =
        if s.message.subject.is_empty() { tr("(no subject)") } else { &s.message.subject };
    let to = names(&s.message.to);
    let mut subtitle = match s.status {
        ScheduleStatus::Pending if s.attempts > 0 => {
            trf!("To {to} · retry {}", to = to, when(s.send_at))
        }
        ScheduleStatus::Pending => trf!("To {to} · {}", to = to, when(s.send_at)),
        ScheduleStatus::Sending => trf!("To {to} · sending…", to = to),
        ScheduleStatus::Failed => trf!("To {to} · could not be sent", to = to),
    };
    if let Some(e) = &s.last_error {
        subtitle.push_str(&format!("\n{e}"));
    }
    if let Some(d) = s.follow_up_days {
        subtitle.push_str(&trf!("\nReminder after {d} days without a reply", d = d));
    }
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(subject).as_str())
        .subtitle(glib::markup_escape_text(&subtitle).as_str())
        .build();
    let icon = match s.status {
        ScheduleStatus::Failed => "dialog-warning-symbolic",
        _ => "mail-send-symbolic",
    };
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    if s.status == ScheduleStatus::Sending {
        return row;
    }

    let send = icon_button("mail-send-symbolic", tr("Send now"));
    let edit = icon_button("document-edit-symbolic", tr("Edit (it stops being scheduled)"));
    let cancel = icon_button("user-trash-symbolic", tr("Cancel sending"));
    let id = s.id;
    {
        let (svc, t, r) = (service.clone(), toasts.clone(), refresh.clone());
        send.connect_clicked(move |b| {
            b.set_sensitive(false);
            let (svc, t, r) = (svc.clone(), t.clone(), r.clone());
            glib::spawn_future_local(async move {
                let s2 = svc.clone();
                let res = run_bg(async move { s2.send_scheduled_now(id).await }).await;
                let msg = match res {
                    Ok(o) => match o.result {
                        Ok(_) => tr("Message sent").to_string(),
                        Err(e) => trf!("Could not send: {e}", e = e),
                    },
                    Err(e) => e.to_string(),
                };
                t.add_toast(adw::Toast::new(&msg));
                crate::labels::refresh_mail();
                r();
            });
        });
    }
    {
        let (svc, t, d, parent, account) =
            (service.clone(), toasts.clone(), dialog.clone(), parent.clone(), s.account_id);
        edit.connect_clicked(move |_| match svc.cancel_scheduled(id) {
            Ok(msg) => {
                d.close();
                crate::compose::present(&parent, &svc, account, msg, None, |_| {
                    crate::labels::refresh_mail()
                });
            }
            Err(e) => t.add_toast(adw::Toast::new(&e.to_string())),
        });
    }
    {
        let (svc, t, r) = (service.clone(), toasts.clone(), refresh);
        cancel.connect_clicked(move |_| {
            match svc.cancel_scheduled(id) {
                Ok(_) => t.add_toast(adw::Toast::new(tr("Sending cancelled"))),
                Err(e) => t.add_toast(adw::Toast::new(&e.to_string())),
            }
            r();
        });
    }
    row.add_suffix(&send);
    row.add_suffix(&edit);
    row.add_suffix(&cancel);
    row
}

fn follow_row(
    f: &FollowUp,
    service: &Arc<Service>,
    toasts: &adw::ToastOverlay,
    refresh: Rc<dyn Fn()>,
) -> adw::ActionRow {
    let subject = if f.subject.is_empty() { tr("(no subject)") } else { &f.subject };
    let who = names(&f.recipients);
    let subtitle = match f.status {
        FollowUpStatus::Due => trf!("{who} · no reply since {}", who = who, when(f.sent_at)),
        _ => trf!("{who} · reminder {}", who = who, when(f.due_at)),
    };
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(subject).as_str())
        .subtitle(glib::markup_escape_text(&subtitle).as_str())
        .build();
    let icon =
        if f.status == FollowUpStatus::Due { "alarm-symbolic" } else { "mail-replied-symbolic" };
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    let snooze = icon_button("appointment-soon-symbolic", tr("Remind in 2 days"));
    let dismiss = icon_button("object-select-symbolic", tr("No longer needed"));
    let id = f.id;
    {
        let (svc, t, r) = (service.clone(), toasts.clone(), refresh.clone());
        snooze.connect_clicked(move |_| {
            match svc.snooze_follow_up(id, 2) {
                Ok(f) => {
                    t.add_toast(adw::Toast::new(&trf!("You will be reminded {}", when(f.due_at))))
                }
                Err(e) => t.add_toast(adw::Toast::new(&e.to_string())),
            }
            r();
        });
    }
    {
        let (svc, t, r) = (service.clone(), toasts.clone(), refresh);
        dismiss.connect_clicked(move |_| {
            if let Err(e) = svc.dismiss_follow_up(id) {
                t.add_toast(adw::Toast::new(&e.to_string()));
            }
            r();
        });
    }
    row.add_suffix(&snooze);
    row.add_suffix(&dismiss);
    row
}

// ---------------------------------------------------------------------------
// Preferences → Sending
// ---------------------------------------------------------------------------

pub struct Prefs {
    undo: adw::SpinRow,
    morning: adw::SpinRow,
    afternoon: adw::SpinRow,
    attempts: adw::SpinRow,
    notify_sent: adw::SwitchRow,
    days: adw::SpinRow,
    flag: adw::SwitchRow,
    notify_due: adw::SwitchRow,
    keep: adw::SpinRow,
}

impl Prefs {
    pub fn apply(&self, c: &mut Config) {
        let n = |s: &adw::SpinRow| s.value() as u32;
        c.send_later.undo_seconds = n(&self.undo);
        c.send_later.morning_hour = n(&self.morning);
        c.send_later.afternoon_hour = n(&self.afternoon);
        c.send_later.max_attempts = n(&self.attempts);
        c.send_later.notify = self.notify_sent.is_active();
        c.follow_up.default_days = n(&self.days);
        c.follow_up.flag_when_due = self.flag.is_active();
        c.follow_up.notify = self.notify_due.is_active();
        c.follow_up.keep_done_days = n(&self.keep);
    }
}

pub fn preset_icon(p: SendLaterPreset) -> &'static str {
    match p {
        SendLaterPreset::InOneHour => "alarm-symbolic",
        SendLaterPreset::ThisAfternoon => "daytime-sunset-symbolic",
        SendLaterPreset::TomorrowMorning => "daytime-sunrise-symbolic",
        SendLaterPreset::NextMonday => "x-office-calendar-symbolic",
    }
}

pub fn page(dialog: &adw::PreferencesDialog, service: &Arc<Service>, c: &Config) -> Prefs {
    let page = adw::PreferencesPage::builder()
        .title(tr("Sending"))
        .icon_name("mail-send-symbolic")
        .build();
    dialog.add(&page);
    let spin = |title: &str, subtitle: &str, min: f64, max: f64, value: u32| {
        let row = adw::SpinRow::with_range(min, max, 1.0);
        row.set_title(title);
        row.set_subtitle(subtitle);
        row.set_value(f64::from(value));
        row
    };
    let switch = |title: &str, subtitle: &str, on: bool| {
        adw::SwitchRow::builder().title(title).subtitle(subtitle).active(on).build()
    };
    let (s, f) = (&c.send_later, &c.follow_up);
    let p = Prefs {
        undo: spin(
            tr("Undo send (seconds)"),
            tr("The message waits this long before going out. 0: sent immediately"),
            0.0,
            60.0,
            s.undo_seconds,
        )
        .with_icon("edit-undo-symbolic"),
        morning: spin(
            tr("“Morning” hour"),
            tr("For “tomorrow” and “Monday”"),
            0.0,
            23.0,
            s.morning_hour,
        )
        .with_icon("daytime-sunrise-symbolic"),
        afternoon: spin(tr("“This afternoon” hour"), "", 0.0, 23.0, s.afternoon_hour)
            .with_icon("daytime-sunset-symbolic"),
        attempts: spin(
            tr("Attempts on failure"),
            tr("Retried after 1, 2, 4… minutes; then it notifies you"),
            1.0,
            50.0,
            s.max_attempts,
        )
        .with_icon("view-refresh-symbolic"),
        notify_sent: switch(
            tr("Notify when a scheduled message is sent"),
            tr("Failures are always notified"),
            s.notify,
        )
        .with_icon("preferences-system-notifications-symbolic"),
        days: spin(
            tr("Default days"),
            tr("What the composer suggests"),
            1.0,
            365.0,
            f.default_days,
        )
        .with_icon("x-office-calendar-symbolic"),
        flag: switch(tr("Star the sent message when due"), tr("Stars it in Sent"), f.flag_when_due)
            .with_icon("starred-symbolic"),
        notify_due: switch(tr("Notify when due"), tr("Desktop notification"), f.notify)
            .with_icon("preferences-system-notifications-symbolic"),
        keep: spin(
            tr("Keep finished ones (days)"),
            tr("Answered or dismissed follow-ups"),
            0.0,
            3650.0,
            f.keep_done_days,
        )
        .with_icon("document-open-recent-symbolic"),
    };
    let g = adw::PreferencesGroup::builder()
        .title(tr("Send later"))
        .description(tr(
            "Clock button in the composer. Scheduled messages go out while Rustlook is open.",
        ))
        .build();
    for r in [
        p.undo.upcast_ref::<gtk::Widget>(),
        p.morning.upcast_ref(),
        p.afternoon.upcast_ref(),
        p.attempts.upcast_ref(),
        p.notify_sent.upcast_ref(),
    ] {
        g.add(r);
    }
    page.add(&g);
    let g = adw::PreferencesGroup::builder()
        .title(tr("Follow-up"))
        .description(tr(
            "“Remind me if nobody replies”: goes away by itself when the reply arrives.",
        ))
        .build();
    for r in [
        p.days.upcast_ref::<gtk::Widget>(),
        p.flag.upcast_ref(),
        p.notify_due.upcast_ref(),
        p.keep.upcast_ref(),
    ] {
        g.add(r);
    }
    let open = adw::ActionRow::builder()
        .title(tr("View scheduled messages and follow-ups"))
        .activatable(true)
        .build()
        .with_icon("alarm-symbolic");
    open.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let (svc, d) = (service.clone(), dialog.clone());
    open.connect_activated(move |_| present_list(&d, &svc));
    g.add(&open);
    page.add(&g);
    p
}
