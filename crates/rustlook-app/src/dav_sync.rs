// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendar and contacts sync (CalDAV/CardDAV) from the interface.

use adw::prelude::*;
use gtk::glib;
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use rustlook_service::live::DavResults;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(false) };
    /// What shows the calendar, contacts and tasks again; it belongs to each view's button.
    static VIEWS: RefCell<Vec<Weak<dyn Fn()>>> = const { RefCell::new(Vec::new()) };
}

/// Shows again what the open views have on screen.
fn refresh_views() {
    let views: Vec<_> = VIEWS.with(|l| {
        l.borrow_mut().retain(|w| w.strong_count() > 0);
        l.borrow().iter().filter_map(Weak::upgrade).collect()
    });
    for refresh in views {
        refresh();
    }
}

/// Changes received and errors of a sync, with the name of each account.
fn summary(service: &Service, results: DavResults) -> (usize, Vec<String>) {
    crate::conflicts::refresh(service);
    let accounts = service.dav_accounts().unwrap_or_default();
    let (mut changes, mut errors) = (0, Vec::new());
    for (id, r) in results {
        match r {
            Ok(r) => changes += r.downloaded + r.deleted,
            Err(e) => {
                let name = accounts.iter().find(|a| a.id == id).map(|a| a.name.as_str());
                errors.push(format!("{}: {e}", name.unwrap_or("?")));
            }
        }
    }
    (changes, errors)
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
        let results = crate::run_bg({
            let svc = svc.clone();
            async move { svc.sync_all_dav().await }
        })
        .await;
        RUNNING.set(false);
        let (changes, errors) = summary(&svc, results);
        if changes > 0 {
            refresh_views();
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
    refresh: impl Fn() + 'static,
) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(tr("Sync calendars and contacts"))
        .build();
    let refresh: Rc<dyn Fn()> = Rc::new(refresh);
    VIEWS.with(|l| l.borrow_mut().push(Rc::downgrade(&refresh)));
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

/// Syncs at startup, when something changes (here or there, if `calendar.instant`) and every
/// `calendar.sync_minutes` minutes (silently).
pub fn start_auto(service: &Arc<Service>) {
    let has = |s: &Service| s.dav_accounts().map(|v| !v.is_empty()).unwrap_or(false);
    if has(service) {
        sync_all(service, |_| {});
    }
    {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<DavResults>(4);
        let svc = service.clone();
        crate::RUNTIME.spawn(async move { svc.watch_dav(tx).await });
        let svc = service.clone();
        glib::spawn_future_local(async move {
            let mut last_errors = Vec::new();
            while let Some(results) = rx.recv().await {
                let (changes, errors) = summary(&svc, results);
                if changes > 0 {
                    refresh_views();
                }
                // Without a connection it would be the same one every minute.
                if errors != last_errors {
                    for e in &errors {
                        tracing::warn!("DAV sync: {e}");
                    }
                    last_errors = errors;
                }
            }
        });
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
