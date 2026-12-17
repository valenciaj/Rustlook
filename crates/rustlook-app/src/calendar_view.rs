// SPDX-License-Identifier: GPL-3.0-or-later
//! Vista de calendario: mes a la izquierda (días con eventos marcados) y, a la
//! derecha, la agenda del día elegido y los seis siguientes.

use adw::prelude::*;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone, Utc};
use rustlook_core::Occurrence;
use rustlook_service::Service;
use std::rc::Rc;
use std::sync::Arc;

/// Días que muestra la agenda a partir del elegido.
const AGENDA_DAYS: i64 = 7;

struct CalendarView {
    service: Arc<Service>,
    month: gtk::Calendar,
    agenda: gtk::ListBox,
    title: adw::WindowTitle,
}

fn local_midnight(d: NaiveDate) -> chrono::DateTime<Utc> {
    let naive = d.and_time(NaiveTime::MIN);
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.to_utc())
        .unwrap_or_else(|| naive.and_utc())
}

/// Día que muestra una aparición (los de día completo van en UTC, sin hora).
fn local_day(o: &Occurrence) -> NaiveDate {
    if o.event.event.all_day {
        o.start.date_naive()
    } else {
        o.start.with_timezone(&Local).date_naive()
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn day_label(d: NaiveDate) -> String {
    const DAYS: [&str; 7] =
        ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"];
    const MONTHS: [&str; 12] = [
        "enero",
        "febrero",
        "marzo",
        "abril",
        "mayo",
        "junio",
        "julio",
        "agosto",
        "septiembre",
        "octubre",
        "noviembre",
        "diciembre",
    ];
    let today = Local::now().date_naive();
    let base = format!(
        "{} {} de {}",
        DAYS[d.weekday().num_days_from_monday() as usize],
        d.day(),
        MONTHS[d.month0() as usize]
    );
    capitalize(&match (d - today).num_days() {
        0 => format!("hoy, {base}"),
        1 => format!("mañana, {base}"),
        _ => base,
    })
}

impl CalendarView {
    fn selected(&self) -> NaiveDate {
        let d = self.month.date();
        NaiveDate::from_ymd_opt(d.year(), d.month() as u32, d.day_of_month() as u32)
            .unwrap_or_else(|| Local::now().date_naive())
    }

    fn refresh(self: &Rc<Self>) {
        self.refresh_marks();
        self.refresh_agenda();
    }

    /// Marca en el mes visible los días que tienen algo.
    fn refresh_marks(&self) {
        self.month.clear_marks();
        let (y, m) = (self.month.year(), self.month.month() as u32 + 1);
        let Some(first) = NaiveDate::from_ymd_opt(y, m, 1) else { return };
        let next = first.checked_add_months(chrono::Months::new(1)).unwrap_or(first);
        let Ok(occ) = self.service.agenda(local_midnight(first), local_midnight(next), None) else {
            return;
        };
        for o in &occ {
            // Un evento de varios días marca todos sus días dentro del mes.
            let mut d = local_day(o).max(first);
            let last = if o.event.event.all_day {
                (o.end - Duration::seconds(1)).date_naive()
            } else {
                (o.end - Duration::seconds(1)).with_timezone(&Local).date_naive()
            };
            while d <= last && d < next {
                self.month.mark_day(d.day());
                d += Duration::days(1);
            }
        }
    }

    fn refresh_agenda(self: &Rc<Self>) {
        let day = self.selected();
        self.title.set_subtitle(&day_label(day));
        while let Some(row) = self.agenda.row_at_index(0) {
            self.agenda.remove(&row);
        }
        let to = day + Duration::days(AGENDA_DAYS);
        let occ =
            self.service.agenda(local_midnight(day), local_midnight(to), None).unwrap_or_default();
        if occ.is_empty() {
            let row = adw::ActionRow::builder()
                .title("Nada en estos días")
                .subtitle("Pulsa + para crear un evento.")
                .build();
            row.set_activatable(false);
            self.agenda.append(&row);
            return;
        }
        let mut current: Option<NaiveDate> = None;
        for o in occ {
            let d = local_day(&o).max(day);
            if current != Some(d) {
                current = Some(d);
                let header = gtk::Label::builder()
                    .label(day_label(d))
                    .xalign(0.0)
                    .css_classes(["heading"])
                    .margin_top(12)
                    .margin_start(12)
                    .margin_bottom(4)
                    .build();
                let hrow = gtk::ListBoxRow::builder()
                    .child(&header)
                    .activatable(false)
                    .selectable(false)
                    .build();
                self.agenda.append(&hrow);
            }
            let e = &o.event.event;
            let when = if e.all_day {
                "Todo el día".to_string()
            } else {
                format!(
                    "{} – {}",
                    o.start.with_timezone(&Local).format("%H:%M"),
                    o.end.with_timezone(&Local).format("%H:%M")
                )
            };
            let mut subtitle = when;
            if !e.location.is_empty() {
                subtitle.push_str(&format!(" · {}", e.location));
            }
            let row = adw::ActionRow::builder()
                .title(gtk::glib::markup_escape_text(&e.summary).as_str())
                .subtitle(gtk::glib::markup_escape_text(&subtitle).as_str())
                .activatable(true)
                .build();
            if e.rrule.is_some() {
                row.add_suffix(&gtk::Image::from_icon_name("media-playlist-repeat-symbolic"));
            }
            let (this, ev) = (self.clone(), o.event.clone());
            row.connect_activated(move |r| {
                let this2 = this.clone();
                crate::event_dialog::present(r, &this.service, Some(ev.clone()), d, move || {
                    this2.refresh()
                });
            });
            self.agenda.append(&row);
        }
    }
}

pub fn build(service: &Arc<Service>) -> gtk::Widget {
    let month = gtk::Calendar::builder()
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .valign(gtk::Align::Start)
        .build();
    let agenda = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(12)
        .valign(gtk::Align::Start)
        .build();
    let title = adw::WindowTitle::new("Calendario", "");
    let view =
        Rc::new(CalendarView { service: service.clone(), month: month.clone(), agenda, title });

    let today = gtk::Button::builder().label("Hoy").build();
    let add =
        gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text("Evento nuevo").build();
    let side_header = adw::HeaderBar::new();
    side_header.pack_start(&today);
    let side = adw::ToolbarView::new();
    side.add_top_bar(&side_header);
    side.set_content(Some(&month));
    let side_page = adw::NavigationPage::builder().title("Calendario").child(&side).build();

    let toasts = adw::ToastOverlay::new();
    let content_header = adw::HeaderBar::builder().title_widget(&view.title).build();
    content_header.pack_end(&add);
    {
        let v = view.clone();
        side_header.pack_end(&crate::dav_sync::button(service, &toasts, move || v.refresh()));
    }
    let content = adw::ToolbarView::new();
    content.add_top_bar(&content_header);
    content.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .child(&adw::Clamp::builder().maximum_size(720).child(&view.agenda).build())
            .vexpand(true)
            .build(),
    ));
    let content_page = adw::NavigationPage::builder().title("Agenda").child(&content).build();
    let split = adw::NavigationSplitView::builder()
        .sidebar(&side_page)
        .content(&content_page)
        .min_sidebar_width(300.0)
        .build();

    {
        let v = view.clone();
        month.connect_day_selected(move |_| v.refresh_agenda());
    }
    for prop in ["month", "year"] {
        let v = view.clone();
        month.connect_notify_local(Some(prop), move |_, _| v.refresh_marks());
    }
    {
        let m = month.clone();
        today.connect_clicked(move |_| {
            if let Ok(now) = gtk::glib::DateTime::now_local() {
                m.select_day(&now);
            }
        });
    }
    {
        let v = view.clone();
        add.connect_clicked(move |b| {
            let v2 = v.clone();
            crate::event_dialog::present(b, &v.service, None, v.selected(), move || v2.refresh());
        });
    }
    view.refresh();
    // Al volver a la vista, por si hubo cambios (API, sincronización).
    {
        let v = view.clone();
        split.connect_map(move |_| v.refresh());
    }
    toasts.set_child(Some(&split));
    toasts.upcast()
}
