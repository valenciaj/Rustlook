// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendar and contacts sync (CalDAV/CardDAV) from the interface.

use adw::prelude::*;
use gtk::glib;
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::Cell;
use std::sync::Arc;

thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// Syncs every DAV account in the background. `done` receives a text to show if there were
/// errors or changes (or `None` if there is nothing to tell).
pub fn sync_all(service: &Arc<Service>, done: impl FnOnce(Option<String>) + 'static) {
    if RUNNING.get() {
        return;
    }
    if service.dav_accounts().map(|v| v.is_empty()).unwrap_or(true) {
        return done(Some(
            tr("Add a CalDAV/CardDAV account in Preferences → Calendars and contacts").into(),
        ));
    }
    RUNNING.set(true);
    let svc = service.clone();
    glib::spawn_future_local(async move {
        let names: Vec<(i64, String)> =
            svc.dav_accounts().unwrap_or_default().into_iter().map(|a| (a.id, a.name)).collect();
        let results = crate::run_bg({
            let svc = svc.clone();
            async move { svc.sync_all_dav().await }
        })
        .await;
        RUNNING.set(false);
        crate::conflicts::refresh(&svc);
        let mut changes = 0;
        let mut errors = Vec::new();
        for (id, r) in results {
            match r {
                Ok(r) => changes += r.downloaded + r.deleted,
                Err(e) => {
                    let name = names.iter().find(|(i, _)| *i == id).map(|(_, n)| n.as_str());
                    errors.push(format!("{}: {e}", name.unwrap_or("?")));
                }
            }
        }
        done(if !errors.is_empty() {
            Some(errors.join("\n"))
        } else if changes > 0 {
            Some(trf!("Calendars and contacts up to date ({changes} changes)", changes = changes))
        } else {
            None
        });
    });
}

/// "Sync" button for the calendar and contacts views.
pub fn button(
    service: &Arc<Service>,
    toasts: &adw::ToastOverlay,
    refresh: impl Fn() + Clone + 'static,
) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(tr("Sync calendars and contacts"))
        .build();
    let (svc, toasts) = (service.clone(), toasts.clone());
    b.connect_clicked(move |b| {
        b.set_sensitive(false);
        let (b, toasts, refresh) = (b.clone(), toasts.clone(), refresh.clone());
        sync_all(&svc, move |msg| {
            b.set_sensitive(true);
            refresh();
            if let Some(m) = msg {
                toasts.add_toast(adw::Toast::new(&m));
            }
        });
    });
    b
}

/// Syncs at startup and every `calendar.sync_minutes` minutes (silently).
pub fn start_auto(service: &Arc<Service>) {
    let has = |s: &Service| s.dav_accounts().map(|v| !v.is_empty()).unwrap_or(false);
    if has(service) {
        sync_all(service, |_| {});
    }
    let svc = service.clone();
    let minutes = Cell::new(0u32);
    glib::timeout_add_seconds_local(60, move || {
        minutes.set(minutes.get() + 1);
        let every = svc.settings().calendar.sync_minutes;
        if every > 0 && minutes.get() >= every && has(&svc) {
            minutes.set(0);
            sync_all(&svc, |m| {
                if let Some(m) = m {
                    tracing::warn!("DAV sync: {m}");
                }
            });
        }
        glib::ControlFlow::Continue
    });
}
