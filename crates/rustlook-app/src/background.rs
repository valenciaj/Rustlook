// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeps Rustlook running when its window is closed, so that mail, tasks and scheduled messages
//! go on and their notifications arrive. "Quit" (menu or Ctrl+Q) is what ends it.

use crate::icons::RowIcon;
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_core::config::Config;
use rustlook_i18n::tr;
use rustlook_service::{Service, config};
use std::sync::Arc;

const NOTICE_ID: &str = "background";
/// Longest wait for a draft to be saved when quitting.
const QUIT_SECONDS: u32 = 15;

/// On Linux the window is hidden: opening Rustlook again shows it. macOS and Windows do not
/// reliably tell a running application that it has been opened again, so there the window goes
/// to the Dock or the taskbar instead, from where it can always be brought back.
const HIDES: bool = cfg!(target_os = "linux");

/// Decides what closing `window` does and adds the "quit" action.
pub fn install(window: &adw::ApplicationWindow, service: &Arc<Service>) {
    let svc = service.clone();
    window.connect_close_request(move |w| {
        // Without accounts there is nothing to wait for.
        let accounts = svc.store().accounts().is_ok_and(|a| !a.is_empty());
        if !accounts || !svc.settings().background.keep_running {
            return glib::Propagation::Proceed;
        }
        if HIDES {
            w.set_visible(false);
            explain_once(&svc);
        } else {
            w.minimize();
        }
        glib::Propagation::Stop
    });
    let Some(app) = window.application() else { return };
    window.connect_show(|w| {
        if let Some(app) = w.application() {
            app.withdraw_notification(NOTICE_ID);
        }
    });
    let action = gio::SimpleAction::new("quit", None);
    let weak = window.downgrade();
    action.connect_activate(move |_, _| {
        if let Some(w) = weak.upgrade() {
            quit(&w);
        }
    });
    app.add_action(&action);
}

/// Shows the window that is already open, if any. Returns whether there was one.
pub fn show_open_window(app: &adw::Application) -> bool {
    let window = app.windows().into_iter().next();
    if let Some(w) = &window {
        w.present();
    }
    window.is_some()
}

/// Keeps the application alive until the returned guard is dropped, even without windows.
pub fn hold() -> Option<gio::ApplicationHoldGuard> {
    gio::Application::default().map(|app| app.hold())
}

/// Closes the window for good. The application ends when nothing holds it any more.
pub fn quit(window: &adw::ApplicationWindow) {
    let app = window.application();
    window.set_visible(false);
    // Closing the dialogs saves the draft being written and the settings being changed.
    while let Some(dialog) = window.visible_dialog() {
        dialog.force_close();
        if window.visible_dialog().as_ref() == Some(&dialog) {
            break;
        }
    }
    window.destroy();
    if let Some(app) = app {
        app.withdraw_notification(NOTICE_ID);
        glib::timeout_add_seconds_local_once(QUIT_SECONDS, move || {
            // Unless it has been opened again in the meantime.
            if app.windows().is_empty() {
                app.quit();
            }
        });
    }
}

/// The first time, says that Rustlook is still running and how to quit.
fn explain_once(service: &Arc<Service>) {
    let mut settings = service.settings();
    if !settings.background.explain {
        return;
    }
    settings.background.explain = false;
    service.set_settings(&settings);
    // From the file, so that nothing else changes in it.
    let saved = config::default_config_path().and_then(|path| {
        let mut c = config::load(&path)?;
        c.background.explain = false;
        config::save(&path, &c)
    });
    if let Err(e) = saved {
        tracing::warn!(error = %e, "could not save the configuration");
    }
    let Some(app) = gio::Application::default() else { return };
    let n = gio::Notification::new(tr("Rustlook is still open"));
    n.set_body(Some(tr("It will keep notifying you. You can change this in Preferences.")));
    n.set_icon(&gio::ThemedIcon::new(crate::APP_ID));
    n.set_default_action("app.activate");
    n.add_button(tr("Quit"), "app.quit");
    app.send_notification(Some(NOTICE_ID), &n);
}

/// Row of Preferences → General → Notifications.
pub fn row(c: &Config) -> adw::SwitchRow {
    adw::SwitchRow::builder()
        .title(tr("Keep running when the window is closed"))
        .subtitle(if HIDES {
            tr("Open Rustlook again to show the window. To end it: Menu > Quit")
        } else {
            tr("Closing the window minimises it. To end it: Menu > Quit")
        })
        .active(c.background.keep_running)
        .build()
        .with_icon("view-restore-symbolic")
}
