// SPDX-License-Identifier: GPL-3.0-or-later
//! Icon in the system tray of KDE Plasma: brings back the hidden window, has a small menu and says
//! how many unread messages there are.
//!
//! It is a StatusNotifierItem. Plasma calls it over D-Bus in tokio, and what it asks for is done in
//! GTK's thread.

use crate::{APP_ID, RUNTIME, tray_actions};
use gtk::glib;
use gtk::prelude::*;
use ksni::menu::StandardItem;
use ksni::{Handle, MenuItem, ToolTip, TrayMethods};
use rustlook_i18n::tr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Plasma has a tray with the icon now.
static SHOWN: AtomicBool = AtomicBool::new(false);
static HANDLE: OnceLock<Handle<Tray>> = OnceLock::new();

struct Tray {
    tip: String,
}

/// Does something in GTK's thread. `token` is the permission of Wayland to come to the front.
fn in_gtk(token: Option<String>, what: fn()) {
    glib::MainContext::default().invoke(move || {
        if let Some(token) = token
            && let Some(app) = gtk::gio::Application::default().and_downcast::<gtk::Application>()
            && let Some(w) = app.windows().iter().find(|w| w.is::<adw::ApplicationWindow>())
        {
            w.set_startup_id(&token);
        }
        what();
    });
}

fn open() {
    tray_actions::run("app.activate");
}

fn item(label: &str, icon: &str, what: fn()) -> MenuItem<Tray> {
    StandardItem {
        label: label.into(),
        icon_name: icon.into(),
        activate: Box::new(move |_, token| in_gtk(token, what)),
        ..Default::default()
    }
    .into()
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        APP_ID.into()
    }

    fn title(&self) -> String {
        "Rustlook".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::Communications
    }

    fn icon_name(&self) -> String {
        APP_ID.into()
    }

    /// Where the icon is, when it is not installed in the system.
    fn icon_theme_path(&self) -> String {
        if std::env::var_os("APPIMAGE").is_none() && std::env::var_os("SNAP").is_none() {
            return String::new();
        }
        std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.parent()?.join("share/icons")))
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip { title: self.tip.clone(), ..Default::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32, token: Option<String>) {
        in_gtk(token, open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            item(tr("Open Rustlook"), APP_ID, open),
            item(tr("New message"), "mail-message-new", tray_actions::new_message),
            item(tr("Preferences"), "configure", tray_actions::preferences),
            MenuItem::Separator,
            item(tr("Quit"), "application-exit", || tray_actions::run("app.quit")),
        ]
    }

    fn tray_unavailable(&self, _reason: ksni::Error) -> bool {
        SHOWN.store(false, Ordering::Relaxed);
        true
    }

    fn tray_available(&self) {
        SHOWN.store(true, Ordering::Relaxed);
    }
}

/// Is this the desktop of KDE? `desktops` is `XDG_CURRENT_DESKTOP`, names separated by colons.
fn is_kde(desktops: &str) -> bool {
    desktops.split(':').any(|d| d.eq_ignore_ascii_case("KDE"))
}

/// Adds the icon on KDE, until the application ends. Other desktops are left as they are.
pub fn install() {
    if !is_kde(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()) {
        return;
    }
    RUNTIME.spawn(async {
        SHOWN.store(true, Ordering::Relaxed);
        let tray = Tray { tip: tray_actions::tip(0) }
            // Flatpak and Snap do not let it have a D-Bus name for each process.
            .disable_dbus_name(
                std::path::Path::new("/.flatpak-info").exists()
                    || std::env::var_os("SNAP").is_some(),
            )
            // Rustlook may start with the session, before the panel.
            .assume_sni_available(true);
        match tray.spawn().await {
            Ok(handle) => _ = HANDLE.set(handle),
            Err(e) => {
                SHOWN.store(false, Ordering::Relaxed);
                tracing::warn!(error = %e, "the icon could not be added to the system tray");
            }
        }
    });
}

pub fn is_shown() -> bool {
    SHOWN.load(Ordering::Relaxed)
}

/// Says how many unread messages there are when pointing at the icon.
pub fn set_unread(unread: i64) {
    RUNTIME.spawn(async move {
        if let Some(handle) = HANDLE.get() {
            handle.update(|t| t.tip = tray_actions::tip(unread)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::is_kde;

    #[test]
    fn only_on_kde() {
        assert!(is_kde("KDE"));
        assert!(is_kde("plasma:KDE"));
        assert!(!is_kde("ubuntu:GNOME"));
        assert!(!is_kde(""));
    }
}
