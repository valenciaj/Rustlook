// SPDX-License-Identifier: GPL-3.0-or-later
//! Enviar más tarde, deshacer el envío y recordatorios de seguimiento:
//! opciones del redactor, ventana «Programados y seguimiento», comprobación
//! periódica y Preferencias → Envío.

use crate::run_bg;
use adw::prelude::*;
use chrono::{DateTime, Local, TimeZone, Utc};
use gtk::glib;
use rustlook_core::config::Config;
use rustlook_core::{FollowUp, FollowUpStatus, ScheduleStatus, ScheduledMessage, SendLaterPreset};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// Segundos entre comprobaciones de envíos y seguimientos.
const TICK_SECONDS: u32 = 30;

/// Fecha y hora local corta: «hoy 16:00», «mañana 08:00», «lun 21/12 08:00».
pub fn when(d: DateTime<Utc>) -> String {
    let l = d.with_timezone(&Local);
    let today = Local::now().date_naive();
    let day = l.date_naive();
    let time = l.format("%H:%M");
    if day == today {
        format!("hoy a las {time}")
    } else if day == today.succ_opt().unwrap_or(today) {
        format!("mañana a las {time}")
    } else {
        let wd = ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"]
            [l.format("%u").to_string().parse::<usize>().unwrap_or(1) - 1];
        format!("el {wd} {} a las {time}", l.format("%d/%m"))
    }
}

fn names(list: &[rustlook_core::Address]) -> String {
    list.iter()
        .map(|a| a.name.clone().unwrap_or_else(|| a.email.clone()))
        .collect::<Vec<_>>()
        .join(", ")
}

// ---------------------------------------------------------------------------
// Redactor
// ---------------------------------------------------------------------------

/// Opciones de envío del redactor: botón con reloj en la barra.
pub struct ComposeOptions {
    pub button: gtk::MenuButton,
    later: gtk::Switch,
    calendar: gtk::Calendar,
    hour: gtk::SpinButton,
    minute: gtk::SpinButton,
    follow: gtk::Switch,
    days: gtk::SpinButton,
    /// Se avisa al cambiar algo (para cambiar «Enviar» por «Programar»).
    on_change: RefCell<Option<Box<dyn Fn()>>>,
}

impl ComposeOptions {
    pub fn build(service: &Service) -> Rc<Self> {
        let conf = service.settings();
        let later = gtk::Switch::builder().valign(gtk::Align::Center).build();
        let calendar = gtk::Calendar::new();
        let hour = gtk::SpinButton::with_range(0.0, 23.0, 1.0);
        let minute = gtk::SpinButton::with_range(0.0, 55.0, 5.0);
        for s in [&hour, &minute] {
            s.set_orientation(gtk::Orientation::Vertical);
            s.set_wrap(true);
            // Siempre con dos cifras.
            s.connect_output(|s| {
                s.set_text(&format!("{:02}", s.value() as u32));
                glib::Propagation::Stop
            });
        }
        let follow = gtk::Switch::builder().valign(gtk::Align::Center).build();
        let days = gtk::SpinButton::with_range(1.0, 365.0, 1.0);
        days.set_value(f64::from(conf.follow_up.default_days));
        days.set_valign(gtk::Align::Center);

        let button = gtk::MenuButton::builder()
            .icon_name("alarm-symbolic")
            .tooltip_text("Enviar más tarde y seguimiento")
            .build();
        let this = Rc::new(Self {
            button,
            later,
            calendar,
            hour,
            minute,
            follow,
            days,
            on_change: RefCell::new(None),
        });
        this.set_time(
            SendLaterPreset::TomorrowMorning
                .resolve_local(conf.send_later.morning_hour, conf.send_later.afternoon_hour),
        );

        // ---- Contenido del desplegable ----
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .width_request(300)
            .build();
        let title_row = |text: &str, sw: &gtk::Switch| {
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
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
        content.append(&title_row("Enviar más tarde", &this.later));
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
                .label(p.label())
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
        time.append(&gtk::Label::new(Some("Hora")));
        time.append(&this.hour);
        time.append(&gtk::Label::new(Some(":")));
        time.append(&this.minute);
        content.append(&time);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&title_row("Recordarme si no contestan", &this.follow));
        let days_row = gtk::Box::builder().spacing(8).build();
        days_row.append(&gtk::Label::builder().label("Tras").xalign(0.0).build());
        days_row.append(&this.days);
        days_row.append(&gtk::Label::builder().label("días sin respuesta").xalign(0.0).build());
        content.append(&days_row);
        let popover = gtk::Popover::builder().child(&content).build();
        this.button.set_popover(Some(&popover));

        // Cambiar la fecha o la hora activa «más tarde».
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
        for sw in [&this.later, &this.follow] {
            let t = Rc::downgrade(&this);
            sw.connect_active_notify(move |_| {
                if let Some(t) = t.upgrade() {
                    t.refresh();
                }
            });
        }
        // set_time ha activado «más tarde»: se empieza apagado.
        this.later.set_active(false);
        this.refresh();
        this
    }

    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        *self.on_change.borrow_mut() = Some(Box::new(f));
    }

    fn refresh(&self) {
        let on = self.later.is_active() || self.follow.is_active();
        if on {
            self.button.add_css_class("accent");
        } else {
            self.button.remove_css_class("accent");
        }
        let tip = match (self.send_at(), self.follow_up_days()) {
            (Some(at), Some(d)) => format!("Se enviará {} · recordatorio a los {d} días", when(at)),
            (Some(at), None) => format!("Se enviará {}", when(at)),
            (None, Some(d)) => format!("Recordatorio si no contestan en {d} días"),
            (None, None) => "Enviar más tarde y seguimiento".into(),
        };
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

    /// Hora elegida, si «Enviar más tarde» está activo.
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
// Comprobación periódica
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

/// Envía lo que toca y revisa los seguimientos (una vez a la vez).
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
                            &format!("programado-{}", o.id),
                            "Mensaje programado enviado",
                            &o.subject,
                        ),
                        Ok(_) => {}
                        // Los fallos se avisan siempre: si no, el mensaje se queda sin salir.
                        Err(e) if o.gave_up => notify(
                            &format!("programado-{}", o.id),
                            "No se pudo enviar un mensaje programado",
                            &format!("{}: {e}", o.subject),
                        ),
                        Err(_) => {}
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "no se pudieron revisar los envíos programados"),
        }
        match due {
            Ok(list) => {
                for f in list {
                    changed = true;
                    if conf.follow_up.notify {
                        notify(
                            &format!("seguimiento-{}", f.id),
                            "Sin respuesta",
                            &format!("{} · {}", f.subject, names(&f.recipients)),
                        );
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "no se pudieron revisar los seguimientos"),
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

/// Al arrancar y cada 30 s.
pub fn start_auto(service: &Arc<Service>) {
    run_now(service);
    let svc = service.clone();
    glib::timeout_add_seconds_local(TICK_SECONDS, move || {
        run_now(&svc);
        glib::ControlFlow::Continue
    });
}

/// Tras un envío retenido para deshacer: comprueba justo cuando vence.
pub fn run_after(service: &Arc<Service>, seconds: u32) {
    let svc = service.clone();
    glib::timeout_add_seconds_local_once(seconds + 1, move || run_now(&svc));
}

// ---------------------------------------------------------------------------
// Ventana «Programados y seguimiento»
// ---------------------------------------------------------------------------

type Refresh = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

thread_local! {
    /// Recarga la ventana abierta (si la hay) tras un envío o un aviso.
    static LIST_REFRESH: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
}

pub fn present_list(parent: &impl IsA<gtk::Widget>, service: &Arc<Service>) {
    let parent: gtk::Widget = parent.as_ref().clone();
    let page = adw::PreferencesPage::new();
    let scheduled = adw::PreferencesGroup::builder()
        .title("Programados")
        .description("Salen mientras Rustlook está abierto; si estaba cerrado, al abrirlo.")
        .build();
    let follow = adw::PreferencesGroup::builder()
        .title("Esperando respuesta")
        .description("Se quitan solos cuando llega la respuesta.")
        .build();
    page.add(&scheduled);
    page.add(&follow);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&page));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&toasts));
    let dialog = adw::Dialog::builder()
        .title("Programados y seguimiento")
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
                let r = adw::ActionRow::builder().title("Nada programado").build();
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
                let r = adw::ActionRow::builder().title("Nada pendiente").build();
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
        // Rompe el ciclo cierre → refresco → cierre.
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
    let subject = if s.message.subject.is_empty() { "(sin asunto)" } else { &s.message.subject };
    let to = names(&s.message.to);
    let mut subtitle = match s.status {
        ScheduleStatus::Pending if s.attempts > 0 => {
            format!("Para {to} · reintento {}", when(s.send_at))
        }
        ScheduleStatus::Pending => format!("Para {to} · {}", when(s.send_at)),
        ScheduleStatus::Sending => format!("Para {to} · enviándose…"),
        ScheduleStatus::Failed => format!("Para {to} · no se pudo enviar"),
    };
    if let Some(e) = &s.last_error {
        subtitle.push_str(&format!("\n{e}"));
    }
    if let Some(d) = s.follow_up_days {
        subtitle.push_str(&format!("\nRecordatorio a los {d} días sin respuesta"));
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

    let send = icon_button("mail-send-symbolic", "Enviar ya");
    let edit = icon_button("document-edit-symbolic", "Editar (deja de estar programado)");
    let cancel = icon_button("user-trash-symbolic", "Cancelar el envío");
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
                        Ok(_) => "Mensaje enviado".to_string(),
                        Err(e) => format!("No se pudo enviar: {e}"),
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
                Ok(_) => t.add_toast(adw::Toast::new("Envío cancelado")),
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
    let subject = if f.subject.is_empty() { "(sin asunto)" } else { &f.subject };
    let who = names(&f.recipients);
    let subtitle = match f.status {
        FollowUpStatus::Due => format!("{who} · sin respuesta desde {}", when(f.sent_at)),
        _ => format!("{who} · aviso {}", when(f.due_at)),
    };
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(subject).as_str())
        .subtitle(glib::markup_escape_text(&subtitle).as_str())
        .build();
    let icon =
        if f.status == FollowUpStatus::Due { "alarm-symbolic" } else { "mail-replied-symbolic" };
    row.add_prefix(&gtk::Image::from_icon_name(icon));
    let snooze = icon_button("appointment-soon-symbolic", "Recordar dentro de 2 días");
    let dismiss = icon_button("object-select-symbolic", "Ya no hace falta");
    let id = f.id;
    {
        let (svc, t, r) = (service.clone(), toasts.clone(), refresh.clone());
        snooze.connect_clicked(move |_| {
            match svc.snooze_follow_up(id, 2) {
                Ok(f) => {
                    t.add_toast(adw::Toast::new(&format!("Te lo recordaré {}", when(f.due_at))))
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
// Preferencias → Envío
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

pub fn page(dialog: &adw::PreferencesDialog, service: &Arc<Service>, c: &Config) -> Prefs {
    let page =
        adw::PreferencesPage::builder().title("Envío").icon_name("mail-send-symbolic").build();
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
            "Deshacer el envío (segundos)",
            "El mensaje espera este tiempo antes de salir. 0: sale al momento",
            0.0,
            60.0,
            s.undo_seconds,
        ),
        morning: spin(
            "Hora de «por la mañana»",
            "Para «mañana» y «el lunes»",
            0.0,
            23.0,
            s.morning_hour,
        ),
        afternoon: spin("Hora de «esta tarde»", "", 0.0, 23.0, s.afternoon_hour),
        attempts: spin(
            "Intentos si falla",
            "Se reintenta a los 1, 2, 4… minutos; después avisa",
            1.0,
            50.0,
            s.max_attempts,
        ),
        notify_sent: switch(
            "Avisar cuando sale un programado",
            "Los fallos se avisan siempre",
            s.notify,
        ),
        days: spin("Días por defecto", "Lo que propone el redactor", 1.0, 365.0, f.default_days),
        flag: switch(
            "Destacar el mensaje enviado al vencer",
            "Lo marca con estrella en Enviados",
            f.flag_when_due,
        ),
        notify_due: switch("Avisar al vencer", "Notificación de escritorio", f.notify),
        keep: spin(
            "Guardar los terminados (días)",
            "Seguimientos contestados o quitados",
            0.0,
            3650.0,
            f.keep_done_days,
        ),
    };
    let g = adw::PreferencesGroup::builder()
        .title("Enviar más tarde")
        .description("En el redactor, botón del reloj. Los programados salen con Rustlook abierto.")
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
        .title("Seguimiento")
        .description("«Recordarme si no contestan»: se quita solo al llegar la respuesta.")
        .build();
    for r in [
        p.days.upcast_ref::<gtk::Widget>(),
        p.flag.upcast_ref(),
        p.notify_due.upcast_ref(),
        p.keep.upcast_ref(),
    ] {
        g.add(r);
    }
    let open =
        adw::ActionRow::builder().title("Ver programados y seguimientos").activatable(true).build();
    open.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let (svc, d) = (service.clone(), dialog.clone());
    open.connect_activated(move |_| present_list(&d, &svc));
    g.add(&open);
    page.add(&g);
    p
}
