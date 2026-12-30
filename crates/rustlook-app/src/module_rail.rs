// SPDX-License-Identifier: GPL-3.0-or-later
//! Narrow column of icons on the left to switch between Mail, Calendar, Contacts, Tasks,
//! Notes and News, as in Outlook, with the settings at the bottom. The names are in the tooltips.

use crate::shortcuts::{self, Command};
use adw::prelude::*;
use rustlook_i18n::tr;

/// Page of the stack that each command shows.
const PAGES: &[(Command, &str)] = &[
    (Command::ViewMail, "mail"),
    (Command::ViewCalendar, "calendar"),
    (Command::ViewContacts, "contacts"),
    (Command::ViewTasks, "tasks"),
    (Command::ViewNotes, "notes"),
    (Command::ViewFeeds, "feeds"),
];

/// Name of the page that `command` shows, if it is one of the views.
pub fn page_of(command: Command) -> Option<&'static str> {
    PAGES.iter().find(|(c, _)| *c == command).map(|(_, name)| *name)
}

fn title(command: Command) -> &'static str {
    match command {
        Command::ViewCalendar => tr("Calendar"),
        Command::ViewContacts => tr("Contacts"),
        Command::ViewTasks => tr("Tasks"),
        Command::ViewNotes => tr("Notes"),
        Command::ViewFeeds => tr("News"),
        _ => tr("Mail"),
    }
}

/// Button at the bottom that runs an action of the main menu.
fn action_button(icon: &str, title: &'static str, action: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .focus_on_click(false)
        .icon_name(icon)
        .action_name(action)
        .tooltip_text(title)
        .build();
    button.update_property(&[gtk::accessible::Property::Label(title)]);
    button
}

/// One button per page of `stack`, with the icon of the page, and the settings at the bottom.
pub fn build(stack: &adw::ViewStack) -> gtk::Widget {
    let rail = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["toolbar"])
        // macOS draws the buttons of the window in this corner, over what GTK has there.
        .margin_top(if cfg!(target_os = "macos") { 46 } else { 0 })
        .build();
    let mut first: Option<gtk::ToggleButton> = None;
    for &(command, name) in PAGES {
        let Some(child) = stack.child_by_name(name) else { continue };
        let title = title(command);
        let button = gtk::ToggleButton::builder()
            .focus_on_click(false)
            .icon_name(stack.page(&child).icon_name().unwrap_or_default())
            .active(stack.visible_child_name().as_deref() == Some(name))
            .build();
        button.update_property(&[gtk::accessible::Property::Label(title)]);
        shortcuts::tooltip(&button, title, command);
        match &first {
            Some(f) => button.set_group(Some(f)),
            None => first = Some(button.clone()),
        }
        let s = stack.downgrade();
        button.connect_toggled(move |b| {
            if let Some(s) = s.upgrade().filter(|_| b.is_active()) {
                s.set_visible_child_name(name);
            }
        });
        // The view can also change with the keyboard.
        let b = button.downgrade();
        stack.connect_visible_child_name_notify(move |s| {
            if let Some(b) = b.upgrade().filter(|_| s.visible_child_name().as_deref() == Some(name))
            {
                b.set_active(true);
            }
        });
        rail.append(&button);
    }
    rail.append(&gtk::Box::builder().vexpand(true).build());
    for (command, icon, title, action) in [
        (Command::Palette, "utilities-terminal-symbolic", tr("Command palette"), "app.palette"),
        (Command::Accounts, "system-users-symbolic", tr("Accounts"), "app.accounts"),
        (Command::Rules, "view-list-bullet-symbolic", tr("Rules"), "app.rules"),
        (Command::Preferences, "preferences-system-symbolic", tr("Preferences"), "app.preferences"),
        (Command::Shortcuts, "input-keyboard-symbolic", tr("Keyboard shortcuts"), "app.shortcuts"),
    ] {
        let button = action_button(icon, title, action);
        shortcuts::tooltip(&button, title, command);
        rail.append(&button);
    }
    rail.append(&action_button("help-about-symbolic", tr("About Rustlook"), "app.about"));
    // The empty part moves the window, like the header bars next to it.
    gtk::WindowHandle::builder().child(&rail).build().upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_view_has_its_page() {
        assert_eq!(page_of(Command::ViewMail), Some("mail"));
        assert_eq!(page_of(Command::ViewFeeds), Some("feeds"));
        assert_eq!(page_of(Command::Reply), None);
    }
}
