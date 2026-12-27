// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialog to create or edit an event.

use adw::prelude::*;
use chrono::{DateTime, Duration, Local, NaiveDate, NaiveTime, TimeZone, Utc};
use rustlook_core::{Event, NewEvent};
use rustlook_i18n::{msg, tr, trf};
use rustlook_service::Service;
use std::sync::Arc;

/// Recurrences offered (label, RRULE).
const REPEATS: [(&str, Option<&str>); 6] = [
    (msg!("Does not repeat"), None),
    (msg!("Every day"), Some("FREQ=DAILY")),
    (msg!("Every week"), Some("FREQ=WEEKLY")),
    (msg!("Every weekday"), Some("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR")),
    (msg!("Every month"), Some("FREQ=MONTHLY")),
    (msg!("Every year"), Some("FREQ=YEARLY")),
];

/// Name of a recurrence; the rule itself if it is not one of the usual ones.
pub fn repeat_name(rrule: &str) -> &str {
    REPEATS.iter().find(|r| r.1 == Some(rrule)).map_or(rrule, |r| tr(r.0))
}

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

/// Opens the dialog. `existing` = edit; otherwise, creates one on `day`. `on_saved` is called
/// after saving or deleting.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    existing: Option<Event>,
    day: NaiveDate,
    on_saved: impl Fn() + 'static,
) {
    present_at(parent, service, existing, day, None, on_saved)
}

/// Same, but a new event starts at `time` (otherwise, on the next full hour).
pub fn present_at(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    existing: Option<Event>,
    day: NaiveDate,
    time: Option<NaiveTime>,
    on_saved: impl Fn() + 'static,
) {
    // Only calendars with events (not task lists), except the event's own.
    let calendars: Vec<_> = service
        .store()
        .calendars()
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.events || existing.as_ref().is_some_and(|e| e.event.calendar_id == c.id))
        .collect();
    let page = adw::PreferencesPage::new();
    let main = adw::PreferencesGroup::new();
    let title = adw::EntryRow::builder().title(tr("Title")).build();
    let location = adw::EntryRow::builder().title(tr("Place")).build();
    let calendar = adw::ComboRow::builder()
        .title(tr("Calendar"))
        .model(&gtk::StringList::new(
            &calendars.iter().map(|c| c.calendar.name.as_str()).collect::<Vec<_>>(),
        ))
        .visible(calendars.len() > 1)
        .build();
    main.add(&title);
    main.add(&location);
    main.add(&calendar);
    page.add(&main);

    let when = adw::PreferencesGroup::builder().title(tr("When")).build();
    let date = adw::EntryRow::builder().title(tr("Day (YYYY-MM-DD)")).build();
    let all_day = adw::SwitchRow::builder().title(tr("All day")).build();
    let start = adw::EntryRow::builder().title(tr("Starts (HH:MM)")).build();
    let end = adw::EntryRow::builder().title(tr("Ends (HH:MM)")).build();
    let repeat = adw::ComboRow::builder()
        .title(tr("Repeat"))
        .model(&gtk::StringList::new(&REPEATS.map(|r| tr(r.0))))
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
    let guests = crate::guests::Guests::new(service, existing.as_ref());
    page.add(&guests.group);
    all_day.bind_property("active", &start, "visible").invert_boolean().sync_create().build();
    all_day.bind_property("active", &end, "visible").invert_boolean().sync_create().build();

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
                // Rule that is not in the list (e.g. from CalDAV): kept as is.
                None => {
                    repeat.set_subtitle(&trf!("Custom: {}", e.rrule.clone().unwrap()));
                    repeat.set_sensitive(false);
                    custom_rrule = e.rrule.clone();
                }
            }
        }
        None => {
            date.set_text(&day.to_string());
            // Next full hour.
            let next = (Local::now() + Duration::hours(1)).format("%H:00").to_string();
            start.set_text(&next);
            let h: u32 = next[..2].parse().unwrap_or(9);
            end.set_text(&format!("{:02}:00", (h + 1).min(23)));
            if let Some(t) = time {
                start.set_text(&t.format("%H:%M").to_string());
                end.set_text(&(t + Duration::hours(1)).format("%H:%M").to_string());
            }
        }
    }

    let notice = crate::event_reminders::Picker::new(
        &all_day,
        existing.as_ref().map(|e| e.event.reminder).unwrap_or_default(),
    );
    when.add(&notice.row);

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
    guests.label_button(&save);
    let header = adw::HeaderBar::new();
    header.pack_end(&save);
    let delete = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(tr("Delete event"))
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
        .title(if existing.is_some() { tr("Edit event") } else { tr("New event") })
        .content_width(460)
        .content_height(640)
        .child(&view)
        .build();

    let on_saved = std::rc::Rc::new(on_saved);
    {
        let (svc, d, id, on_saved) =
            (service.clone(), dialog.clone(), existing.as_ref().map(|e| e.id), on_saved.clone());
        let (guests, error) = (guests.clone(), error.clone());
        delete.connect_clicked(move |b| {
            let (svc, d, on_saved, error) =
                (svc.clone(), d.clone(), on_saved.clone(), error.clone());
            let delete = move || {
                if let Some(id) = id {
                    let _ = svc.store().delete_event(id);
                }
                d.close();
                on_saved();
            };
            guests.before_delete(b, delete, move |e| {
                error.set_label(e);
                error.set_visible(true);
            });
        });
    }
    let (svc, d) = (service.clone(), dialog.clone());
    let uid = existing.as_ref().map(|e| e.event.uid.clone()).unwrap_or_default();
    // Once saved: if the invitations fail, trying again must not create another event.
    let saved = std::rc::Rc::new(std::cell::Cell::new(existing.as_ref().map(|e| e.id)));
    save.connect_clicked(move |save| {
        let fail = |m: &str| {
            error.set_label(m);
            error.set_visible(true);
        };
        let Ok(day) = date.text().trim().parse::<NaiveDate>() else {
            return fail(tr("The day must be YYYY-MM-DD."));
        };
        let (s, e) = if all_day.is_active() {
            let s = day.and_time(NaiveTime::MIN).and_utc();
            (s, s + Duration::days(1))
        } else {
            let parse = |r: &adw::EntryRow| NaiveTime::parse_from_str(r.text().trim(), "%H:%M");
            let (Ok(a), Ok(b)) = (parse(&start), parse(&end)) else {
                return fail(tr("Times must be HH:MM."));
            };
            let s = to_utc(day, a);
            // If it ends "before" it starts, it finishes the next day.
            let mut e = to_utc(day, b);
            if e < s {
                e += Duration::days(1);
            }
            (s, e)
        };
        let Some(cal) = calendars.get(calendar.selected() as usize) else {
            return fail(tr("There is no calendar."));
        };
        let invited = match guests.check() {
            Ok(g) => g,
            Err(e) => return fail(&e),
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
            reminder: notice.selected(),
        };
        let res = match saved.get() {
            Some(id) => match &existing {
                Some(old) => svc.store().save_event_form(id, &old.event, &new),
                None => svc.store().update_event(id, &new),
            },
            None => svc.store().add_event(&new),
        };
        match res {
            Ok(ev) => {
                saved.set(Some(ev.id));
                let (d, on_saved, error) = (d.clone(), on_saved.clone(), error.clone());
                guests.send(ev.id, invited, save, move |r| {
                    on_saved();
                    match r {
                        Ok(()) => {
                            d.close();
                        }
                        Err(e) => {
                            error.set_label(&e);
                            error.set_visible(true);
                        }
                    }
                });
            }
            Err(e) => fail(&e.to_string()),
        }
    });
    dialog.present(Some(parent));
}
