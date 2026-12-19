// SPDX-License-Identifier: GPL-3.0-or-later
//! Diálogo para crear o editar un evento.

use adw::prelude::*;
use chrono::{DateTime, Duration, Local, NaiveDate, NaiveTime, TimeZone, Utc};
use rustlook_core::{Event, NewEvent};
use rustlook_service::Service;
use std::sync::Arc;

/// Repeticiones que se ofrecen (etiqueta, RRULE).
const REPEATS: [(&str, Option<&str>); 6] = [
    ("No se repite", None),
    ("Cada día", Some("FREQ=DAILY")),
    ("Cada semana", Some("FREQ=WEEKLY")),
    ("Cada día laborable", Some("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR")),
    ("Cada mes", Some("FREQ=MONTHLY")),
    ("Cada año", Some("FREQ=YEARLY")),
];

fn local(d: DateTime<Utc>) -> chrono::DateTime<Local> {
    d.with_timezone(&Local)
}

fn to_utc(date: NaiveDate, time: NaiveTime) -> DateTime<Utc> {
    let naive = date.and_time(time);
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|d| d.to_utc())
        .unwrap_or_else(|| naive.and_utc())
}

/// Abre el diálogo. `existing` = editar; si no, crea uno el día `day`.
/// `on_saved` se llama tras guardar o borrar.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    existing: Option<Event>,
    day: NaiveDate,
    on_saved: impl Fn() + 'static,
) {
    // Solo calendarios con eventos (no listas de tareas), salvo el del propio evento.
    let calendars: Vec<_> = service
        .store()
        .calendars()
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.events || existing.as_ref().is_some_and(|e| e.event.calendar_id == c.id))
        .collect();
    let page = adw::PreferencesPage::new();
    let main = adw::PreferencesGroup::new();
    let title = adw::EntryRow::builder().title("Título").build();
    let location = adw::EntryRow::builder().title("Lugar").build();
    let calendar = adw::ComboRow::builder()
        .title("Calendario")
        .model(&gtk::StringList::new(
            &calendars.iter().map(|c| c.calendar.name.as_str()).collect::<Vec<_>>(),
        ))
        .visible(calendars.len() > 1)
        .build();
    main.add(&title);
    main.add(&location);
    main.add(&calendar);
    page.add(&main);

    let when = adw::PreferencesGroup::builder().title("Cuándo").build();
    let date = adw::EntryRow::builder().title("Día (AAAA-MM-DD)").build();
    let all_day = adw::SwitchRow::builder().title("Todo el día").build();
    let start = adw::EntryRow::builder().title("Empieza (HH:MM)").build();
    let end = adw::EntryRow::builder().title("Termina (HH:MM)").build();
    let repeat = adw::ComboRow::builder()
        .title("Repetir")
        .model(&gtk::StringList::new(&REPEATS.map(|r| r.0)))
        .build();
    for w in [
        date.upcast_ref::<gtk::Widget>(),
        all_day.upcast_ref(),
        start.upcast_ref(),
        end.upcast_ref(),
        repeat.upcast_ref(),
    ] {
        when.add(w);
    }
    page.add(&when);
    all_day.bind_property("active", &start, "visible").invert_boolean().sync_create().build();
    all_day.bind_property("active", &end, "visible").invert_boolean().sync_create().build();

    let notes = adw::PreferencesGroup::builder().title("Notas").build();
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

    // Valores iniciales.
    let mut custom_rrule = None;
    match &existing {
        Some(ev) => {
            let e = &ev.event;
            title.set_text(&e.summary);
            location.set_text(&e.location);
            buffer.set_text(&e.description);
            all_day.set_active(e.all_day);
            let (s, en) = if e.all_day {
                (e.start.naive_utc(), e.end.naive_utc())
            } else {
                (local(e.start).naive_local(), local(e.end).naive_local())
            };
            date.set_text(&s.date().to_string());
            start.set_text(&s.format("%H:%M").to_string());
            end.set_text(&en.format("%H:%M").to_string());
            if let Some(i) = calendars.iter().position(|c| c.id == e.calendar_id) {
                calendar.set_selected(i as u32);
            }
            match REPEATS.iter().position(|r| r.1 == e.rrule.as_deref()) {
                Some(i) => repeat.set_selected(i as u32),
                // Regla que no está en la lista (p. ej. de CalDAV): se conserva tal cual.
                None => {
                    repeat.set_subtitle(&format!("Personalizada: {}", e.rrule.clone().unwrap()));
                    repeat.set_sensitive(false);
                    custom_rrule = e.rrule.clone();
                }
            }
        }
        None => {
            date.set_text(&day.to_string());
            // Siguiente hora en punto.
            let next = (Local::now() + Duration::hours(1)).format("%H:00").to_string();
            start.set_text(&next);
            let h: u32 = next[..2].parse().unwrap_or(9);
            end.set_text(&format!("{:02}:00", (h + 1).min(23)));
        }
    }

    let error = gtk::Label::builder()
        .wrap(true)
        .css_classes(["error"])
        .visible(false)
        .margin_bottom(12)
        .build();
    let save = gtk::Button::builder()
        .label(if existing.is_some() { "Guardar" } else { "Crear" })
        .css_classes(["suggested-action"])
        .build();
    let header = adw::HeaderBar::new();
    header.pack_end(&save);
    let delete = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Borrar evento")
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
        .title(if existing.is_some() { "Editar evento" } else { "Evento nuevo" })
        .content_width(460)
        .content_height(640)
        .child(&view)
        .build();

    let on_saved = std::rc::Rc::new(on_saved);
    {
        let (svc, d, id, on_saved) =
            (service.clone(), dialog.clone(), existing.as_ref().map(|e| e.id), on_saved.clone());
        delete.connect_clicked(move |_| {
            if let Some(id) = id {
                let _ = svc.store().delete_event(id);
            }
            d.close();
            on_saved();
        });
    }
    let (svc, d) = (service.clone(), dialog.clone());
    let uid = existing.as_ref().map(|e| e.event.uid.clone()).unwrap_or_default();
    save.connect_clicked(move |_| {
        let fail = |m: &str| {
            error.set_label(m);
            error.set_visible(true);
        };
        let Ok(day) = date.text().trim().parse::<NaiveDate>() else {
            return fail("El día debe ser AAAA-MM-DD.");
        };
        let (s, e) = if all_day.is_active() {
            let s = day.and_time(NaiveTime::MIN).and_utc();
            (s, s + Duration::days(1))
        } else {
            let parse = |r: &adw::EntryRow| NaiveTime::parse_from_str(r.text().trim(), "%H:%M");
            let (Ok(a), Ok(b)) = (parse(&start), parse(&end)) else {
                return fail("Las horas deben ser HH:MM.");
            };
            let s = to_utc(day, a);
            // Si termina «antes» de empezar, es que acaba al día siguiente.
            let mut e = to_utc(day, b);
            if e < s {
                e += Duration::days(1);
            }
            (s, e)
        };
        let Some(cal) = calendars.get(calendar.selected() as usize) else {
            return fail("No hay ningún calendario.");
        };
        let rrule =
            custom_rrule.clone().or_else(|| REPEATS[repeat.selected() as usize].1.map(Into::into));
        let new = NewEvent {
            calendar_id: cal.id,
            uid: uid.clone(),
            summary: title.text().trim().to_string(),
            description: buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string(),
            location: location.text().trim().to_string(),
            start: s,
            end: e,
            all_day: all_day.is_active(),
            rrule,
        };
        let res = match existing.as_ref() {
            Some(ev) => svc.store().update_event(ev.id, &new).map(|_| ()),
            None => svc.store().add_event(&new).map(|_| ()),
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
}
