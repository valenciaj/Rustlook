// SPDX-License-Identifier: GPL-3.0-or-later
//! Dock and application menu of macOS.

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSMenu};
use objc2_foundation::NSString;
use rustlook_i18n::tr;

fn app() -> Option<Retained<NSApplication>> {
    MainThreadMarker::new().map(NSApplication::sharedApplication)
}

/// Shows the number of unread messages on the icon of the Dock, unless it is zero.
pub fn set_badge(unread: i64) {
    let Some(app) = app() else { return };
    let text = (unread > 0).then(|| NSString::from_str(&unread.to_string()));
    app.dockTile().setBadgeLabel(text.as_deref());
}

/// What GTK leaves to do in the menu bar: its own menu, the first one, is in English because the
/// application does not include GTK's translations; and macOS adds a search box to the help.
pub fn finish_menus() {
    let Some(app) = app() else { return };
    let Some(bar) = app.mainMenu() else { return };
    if let Some(menu) = bar.itemAtIndex(0).and_then(|i| i.submenu()) {
        translate(&menu);
    }
    let last = bar.numberOfItems() - 1;
    if last > 0
        && let Some(help) = bar.itemAtIndex(last).and_then(|i| i.submenu())
    {
        app.setHelpMenu(Some(&help));
    }
}

fn translate(menu: &NSMenu) {
    for item in &menu.itemArray() {
        let title = item.title().to_string();
        // GTK has already put the name of the application where it goes.
        let text = if title.starts_with("About ") {
            tr("About Rustlook")
        } else if title.starts_with("Hide ") && title != "Hide Others" {
            tr("Hide Rustlook")
        } else if title.starts_with("Quit ") {
            tr("Quit Rustlook")
        } else {
            match title.as_str() {
                // It depends on the version of GTK.
                "Settings…" | "Settings" | "Preferences" => tr("Settings…"),
                "Services" => tr("Services"),
                "Hide Others" => tr("Hide others"),
                "Show All" => tr("Show all"),
                _ => continue,
            }
        };
        item.setTitle(&NSString::from_str(text));
    }
}
