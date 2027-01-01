// SPDX-License-Identifier: GPL-3.0-or-later
//! What the icon next to the clock does, the same on KDE Plasma and Windows.

use crate::shortcuts::{self, Command};
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_i18n::trf;

/// Text shown when pointing at the icon.
pub fn tip(unread: i64) -> String {
    match unread {
        0 => "Rustlook".to_string(),
        n => trf!("Rustlook: {n} unread", n = n),
    }
}

/// Runs an action of the application, once the system has finished with the message.
pub fn run(action: &'static str) {
    glib::idle_add_local_once(move || {
        let Some(app) = gio::Application::default() else { return };
        let Some(action) = action.strip_prefix("app.") else { return };
        // Until the database is open there are no actions, but there is a window.
        if app.lookup_action(action).is_some() {
            app.activate_action(action, None);
        } else {
            app.activate();
        }
    });
}

pub fn preferences() {
    run("app.activate");
    run("app.preferences");
}

pub fn new_message() {
    run("app.activate");
    glib::idle_add_local_once(|| {
        let app = gio::Application::default().and_downcast::<gtk::Application>();
        let window = app.and_then(|a| a.active_window()).and_downcast::<adw::ApplicationWindow>();
        // With a dialog open, it is better to see it than to cover it with another one.
        let dialog = window.is_some_and(|w| w.visible_dialog().is_some());
        if shortcuts::is_available(Command::New, dialog) {
            shortcuts::run(Command::ViewMail);
            shortcuts::run(Command::New);
        }
    });
}
