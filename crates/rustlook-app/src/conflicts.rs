// SPDX-License-Identifier: GPL-3.0-or-later
//! Clashes between what was changed here and on the server: the notice above calendar, contacts
//! and tasks, the window to review them and the setting.

use crate::icons::RowIcon;
use adw::prelude::*;
use chrono::{DateTime, Local, Utc};
use gtk::glib;
use rustlook_core::config::Config;
use rustlook_core::{ConflictPolicy, ItemKind, SyncConflict};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

struct Notice {
    banner: glib::WeakRef<adw::Banner>,
    changed: Rc<dyn Fn()>,
}

thread_local! {
    static NOTICES: RefCell<Vec<Notice>> = const { RefCell::new(Vec::new()) };
}

/// Notice for the top of a view, visible while there is something to review. `changed` is called
/// when a clash is settled.
pub fn banner(service: &Arc<Service>, changed: impl Fn() + 'static) -> adw::Banner {
    let banner = adw::Banner::builder().button_label(tr("Review")).build();
    let svc = service.clone();
    banner.connect_button_clicked(move |b| present(b, &svc));
    let svc = service.clone();
    banner.connect_map(move |b| update(b, count(&svc)));
    update(&banner, count(service));
    NOTICES.with_borrow_mut(|n| {
        n.push(Notice { banner: banner.downgrade(), changed: Rc::new(changed) });
    });
    banner
}

fn count(service: &Service) -> usize {
    service.store().sync_conflicts().map(|c| c.len()).unwrap_or(0)
}

fn update(banner: &adw::Banner, n: usize) {
    banner.set_title(&if n == 1 {
        tr("One item was changed both here and on the server").into()
    } else {
        trf!("{n} items were changed both here and on the server", n = n)
    });
    banner.set_revealed(n > 0);
}

/// After a sync or after settling one.
pub fn refresh(service: &Service) {
    let n = count(service);
    NOTICES.with_borrow_mut(|list| {
        list.retain(|x| x.banner.upgrade().map(|b| update(&b, n)).is_some());
    });
}

fn settled(service: &Service) {
    refresh(service);
    let changed: Vec<_> = NOTICES.with_borrow(|l| l.iter().map(|n| n.changed.clone()).collect());
    changed.iter().for_each(|f| f());
}

/// Window with every clash and both versions of each field.
pub fn present(parent: &impl IsA<gtk::Widget>, service: &Arc<Service>) {
    let content = adw::ToolbarView::new();
    content.add_top_bar(&adw::HeaderBar::new());
    let toasts = adw::ToastOverlay::new();
    content.set_content(Some(&toasts));
    let dialog = adw::Dialog::builder()
        .title(tr("Changes to review"))
        .content_width(560)
        .content_height(560)
        .child(&content)
        .build();
    fill(&dialog, &toasts, service);
    dialog.present(Some(parent));
}

fn fill(dialog: &adw::Dialog, toasts: &adw::ToastOverlay, service: &Arc<Service>) {
    let list = match service.store().sync_conflicts() {
        Ok(l) => l,
        Err(e) => return toasts.add_toast(adw::Toast::new(&e.to_string())),
    };
    if list.is_empty() {
        dialog.close();
        return;
    }
    let page = adw::PreferencesPage::new();
    for c in list {
        page.add(&group(&c, dialog, toasts, service));
    }
    toasts.set_child(Some(&page));
}

fn group(
    c: &SyncConflict,
    dialog: &adw::Dialog,
    toasts: &adw::ToastOverlay,
    service: &Arc<Service>,
) -> adw::PreferencesGroup {
    let used = if c.kept_local {
        tr("Now in use: the one from this computer")
    } else {
        tr("Now in use: the one from the server")
    };
    let group = adw::PreferencesGroup::builder()
        .title(glib::markup_escape_text(&c.title))
        .description(used)
        .build();
    let all_day = |other: bool| {
        let f = c.fields.iter().find(|f| f.name == "all_day");
        f.is_some_and(|f| *(if other { &f.other } else { &f.used }) == Value::Bool(true))
    };
    let icon = match c.kind {
        ItemKind::Event => "x-office-calendar-symbolic",
        ItemKind::Task => "object-select-symbolic",
        ItemKind::Contact => "avatar-default-symbolic",
    };
    for f in c.fields.iter().filter(|f| f.used != f.other) {
        let (used, other) = if f.name == "parent_uid" {
            (main_task(service, c.item_id, &f.used), main_task(service, c.item_id, &f.other))
        } else {
            (shown(&f.name, &f.used, all_day(false)), shown(&f.name, &f.other, all_day(true)))
        };
        let (here, server) = if c.kept_local { (used, other) } else { (other, used) };
        let row = adw::ActionRow::builder()
            .title(field_name(&f.name))
            .use_markup(false)
            .subtitle(format!(
                "{}\n{}",
                trf!("This computer: {here}", here = here),
                trf!("Server: {server}", server = server)
            ))
            .build()
            .with_icon(icon);
        group.add(&row);
    }
    let buttons = gtk::Box::builder()
        .spacing(6)
        .homogeneous(true)
        .margin_top(6)
        .halign(gtk::Align::End)
        .build();
    for local in [true, false] {
        let in_use = local == c.kept_local;
        let label = if local { tr("Use this computer's") } else { tr("Use the server's") };
        let b = gtk::Button::builder().label(label).build();
        if in_use {
            b.add_css_class("suggested-action");
        }
        let (d, t, svc, id) = (dialog.clone(), toasts.clone(), service.clone(), c.id);
        b.connect_clicked(move |_| {
            // In its own statement: `settled` needs the store.
            let r = svc.store().resolve_conflict(id, !in_use);
            match r {
                Ok(()) => {
                    settled(&svc);
                    fill(&d, &t, &svc);
                }
                Err(e) => t.add_toast(adw::Toast::new(&e.to_string())),
            }
        });
        buttons.append(&b);
    }
    group.add(&buttons);
    group
}

fn field_name(name: &str) -> &str {
    match name {
        "summary" => tr("Title"),
        "description" => tr("Description"),
        "location" => tr("Location"),
        "start" => tr("Start"),
        "end" => tr("End"),
        "all_day" => tr("All day"),
        "rrule" => tr("Repeat"),
        "reminder" => tr("Notice"),
        "due" => tr("Due date"),
        "priority" => tr("Priority"),
        "status" => tr("Status"),
        "percent" => tr("Done (%)"),
        "completed" => tr("Completed on"),
        "full_name" => tr("Name"),
        "organization" => tr("Organisation"),
        "notes" => tr("Notes"),
        "parent_uid" => tr("Part of"),
        other => other,
    }
}

/// Title of the task with this UID, in the list of the task `id`.
fn main_task(service: &Service, id: i64, uid: &Value) -> String {
    let Some(uid) = uid.as_str() else { return tr("Nothing: it is a main task").into() };
    let store = service.store();
    let title = || {
        let list = store.task(id).ok()?.task.calendar_id;
        let main = store.task_graph().ok()?.by_uid(list, uid)?.id;
        Some(store.task(main).ok()?.task.summary)
    };
    title().unwrap_or_else(|| uid.to_string())
}

fn shown(name: &str, v: &Value, all_day: bool) -> String {
    let empty = || tr("(empty)").to_string();
    match (name, v) {
        ("reminder", v) => match serde_json::from_value(v.clone()) {
            Ok(r) => crate::event_reminders::name(all_day, r),
            Err(_) => v.to_string(),
        },
        ("status", v) => match serde_json::from_value(v.clone()) {
            Ok(s) => crate::task_dialog::status_name(s).into(),
            Err(_) => v.to_string(),
        },
        ("rrule", Value::Null) => tr("Does not repeat").into(),
        ("rrule", Value::String(r)) => crate::event_dialog::repeat_name(r).into(),
        (_, Value::Null) => empty(),
        (_, Value::Bool(b)) => (if *b { tr("Yes") } else { tr("No") }).into(),
        (_, Value::String(s)) if s.trim().is_empty() => empty(),
        ("start" | "end" | "due" | "completed", Value::String(s)) => {
            let Ok(t) = s.parse::<DateTime<Utc>>() else { return s.clone() };
            if all_day && name != "completed" {
                // The end is the day after the last one.
                let last = if name == "end" { t - chrono::Duration::days(1) } else { t };
                crate::calendar_view::day_label(last.date_naive())
            } else {
                t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string()
            }
        }
        (_, Value::String(s)) => s.clone(),
        (_, v) => v.to_string(),
    }
}

/// Preferences > General > Calendar and contacts.
pub fn policy_row(c: &Config) -> adw::ComboRow {
    let row = adw::ComboRow::builder()
        .title(tr("If the same was changed here and on the server"))
        .subtitle(tr("Which one is used. The other is kept for you to review"))
        .model(&gtk::StringList::new(&ConflictPolicy::ALL.map(ConflictPolicy::label)))
        .build()
        .with_icon("emblem-synchronizing-symbolic");
    let selected = ConflictPolicy::ALL.iter().position(|p| *p == c.calendar.conflicts);
    row.set_selected(selected.unwrap_or(0) as u32);
    row
}

pub fn policy(row: &adw::ComboRow) -> ConflictPolicy {
    ConflictPolicy::ALL.get(row.selected() as usize).copied().unwrap_or_default()
}
