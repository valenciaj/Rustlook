// SPDX-License-Identifier: GPL-3.0-or-later
//! Menu bar at the top of the screen, for macOS.
//!
//! It is made of the commands of `shortcuts::COMMANDS`, with the keys in use. Each one is an
//! action of the application, enabled only when it can be run. GTK sees the keys first; macOS
//! uses those of the menu only for what GTK leaves.
//!
//! The first menu, the one of the application, comes with GTK (see `macos.rs`).

use crate::background;
use crate::prefs_dialog::PrefsDialog;
use crate::shortcuts::{self, COMMANDS, Command, Scope};
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_core::FolderRole;
use rustlook_i18n::{msg, tr};
use std::cell::Cell;

const HELP: &str = "https://github.com/valenciaj/Rustlook#readme";

enum Item {
    Command(Command),
    /// A command with a shorter name than in Preferences.
    Named(&'static str, Command),
    /// Text, action and key, if GTK does not give it one.
    Action(&'static str, &'static str, &'static str),
}

use Item::*;

/// Title and sections of each menu.
type Menu = (&'static str, &'static [&'static [Item]]);

const EDIT: &str = msg!("Edit");
const WINDOW: &str = msg!("Window");

/// The actions of the Edit menu have these names because GTK gives them to the system's dialogs.
static MENUS: &[Menu] = &[
    (
        msg!("File"),
        &[
            &[Named(msg!("New"), Command::New)],
            &[Command(Command::Import), Command(Command::Export)],
            &[
                Named(msg!("Save message as…"), Command::SaveAs),
                Command(Command::SavePdf),
                Command(Command::Print),
            ],
            &[Action(msg!("Close"), "app.window-close", "<Meta>w")],
        ],
    ),
    (
        EDIT,
        &[
            &[Action(msg!("Undo"), "text.undo", ""), Action(msg!("Redo"), "text.redo", "")],
            &[
                Action(msg!("Cut"), "clipboard.cut", ""),
                Action(msg!("Copy"), "clipboard.copy", ""),
                Action(msg!("Paste"), "clipboard.paste", ""),
                Action(msg!("Select all"), "selection.select-all", ""),
            ],
            &[Command(Command::Search)],
        ],
    ),
    (
        msg!("View"),
        &[
            &[
                Named(msg!("Mail"), Command::ViewMail),
                Named(msg!("Calendar"), Command::ViewCalendar),
                Named(msg!("Contacts"), Command::ViewContacts),
                Named(msg!("Tasks"), Command::ViewTasks),
                Named(msg!("News"), Command::ViewFeeds),
                Named(msg!("Notes"), Command::ViewNotes),
            ],
            &[Command(Command::Palette)],
        ],
    ),
    (
        msg!("Mailbox"),
        &[
            &[Command(Command::Refresh)],
            &[
                Command(Command::GoTo(FolderRole::Inbox)),
                Command(Command::GoTo(FolderRole::Sent)),
                Command(Command::GoTo(FolderRole::Drafts)),
                Command(Command::GoTo(FolderRole::Archive)),
                Command(Command::GoTo(FolderRole::Junk)),
                Command(Command::GoTo(FolderRole::Trash)),
            ],
            &[Command(Command::Scheduled), Command(Command::Rules), Command(Command::Accounts)],
        ],
    ),
    (
        msg!("Message"),
        &[
            &[Command(Command::Send), Command(Command::Attach)],
            &[Command(Command::Reply), Command(Command::ReplyAll), Command(Command::Forward)],
            &[
                Command(Command::ToggleRead),
                Command(Command::ToggleStar),
                Command(Command::LabelMenu),
            ],
            &[
                Command(Command::Archive),
                Command(Command::Snooze),
                Command(Command::MoveTo),
                Command(Command::Spam),
                Command(Command::NotSpam),
                Command(Command::Delete),
            ],
            &[Command(Command::NextMessage), Command(Command::PreviousMessage)],
        ],
    ),
    (
        msg!("Format"),
        &[
            &[Command(Command::Bold), Command(Command::Italic), Command(Command::Underline)],
            &[Command(Command::InsertLink)],
        ],
    ),
    (
        WINDOW,
        &[&[
            Action(msg!("Minimise"), "app.window-minimise", "<Meta>m"),
            Action(msg!("Zoom"), "app.window-zoom", ""),
        ]],
    ),
    (
        msg!("Help"),
        &[&[Action(msg!("Rustlook help"), "app.help", ""), Command(Command::Shortcuts)]],
    ),
];

thread_local! {
    /// Off while a new shortcut is being read in Preferences.
    static KEYS: Cell<bool> = const { Cell::new(true) };
    static WAITING: Cell<bool> = const { Cell::new(false) };
}

/// Name of the action that runs a command. Those of the main menu already have theirs.
fn action_of(command: Command) -> Option<String> {
    let info = shortcuts::info_of(command)?;
    Some(match info.scope {
        Scope::Menu => info.id.to_string(),
        _ => format!("run-{}", info.id),
    })
}

/// The menu bar, with the keys that `key` gives.
fn model(key: impl Fn(Command) -> Option<String>) -> gio::Menu {
    let bar = gio::Menu::new();
    for (title, sections) in MENUS {
        let menu = gio::Menu::new();
        for items in *sections {
            let section = gio::Menu::new();
            for item in *items {
                let (label, action, key) = match item {
                    Command(c) | Named(_, c) => {
                        let Some(action) = action_of(*c) else { continue };
                        let title = || shortcuts::info_of(*c).map(|i| i.title());
                        let label = match item {
                            Named(name, _) => tr(name).to_string(),
                            _ => title().unwrap_or_default(),
                        };
                        (label, format!("app.{action}"), key(*c))
                    }
                    Action(name, action, key) => {
                        let key = Some(key.to_string()).filter(|k| !k.is_empty());
                        (tr(name).to_string(), action.to_string(), key)
                    }
                };
                let item = gio::MenuItem::new(Some(&label), Some(&action));
                item.set_attribute_value("accel", key.map(|k| k.to_variant()).as_ref());
                section.append_item(&item);
            }
            menu.append_section(None, &section);
        }
        let entry = gio::MenuItem::new_submenu(Some(tr(title)), &menu);
        if *title == WINDOW {
            // macOS adds the list of windows to it.
            let special = "window-submenu".to_variant();
            entry.set_attribute_value("gtk-macos-special", Some(&special));
        }
        bar.append_item(&entry);
    }
    bar
}

fn window(app: &gtk::Application) -> Option<adw::ApplicationWindow> {
    app.windows().into_iter().find_map(|w| w.downcast().ok())
}

/// The Preferences window if it is the one in use, or else the main one.
fn in_front(main: &adw::ApplicationWindow) -> gtk::Window {
    match PrefsDialog::current() {
        Some(p) if p.is_active() => p.upcast(),
        _ => main.clone().upcast(),
    }
}

/// Adds the actions and the menu bar. Call it when the application starts.
pub fn install(app: &adw::Application) {
    let add = |name: &str, f: Box<dyn Fn(&adw::ApplicationWindow)>| {
        let action = gio::SimpleAction::new(name, None);
        let app_ref = app.downgrade();
        action.connect_activate(move |_, _| {
            if let Some(w) = app_ref.upgrade().and_then(|a| window(a.upcast_ref())) {
                f(&w);
            }
        });
        app.add_action(&action);
    };
    for info in COMMANDS.iter().filter(|i| i.scope != Scope::Menu) {
        let command = info.command;
        let Some(name) = action_of(command) else { continue };
        add(
            &name,
            Box::new(move |w| {
                background::bring_back(w);
                shortcuts::run(command);
            }),
        );
    }
    add(
        "window-close",
        Box::new(|w| match (in_front(w), w.visible_dialog()) {
            (front, None) => front.close(),
            (front, Some(_)) if front != *w.upcast_ref::<gtk::Window>() => front.close(),
            (_, Some(d)) => _ = d.close(),
        }),
    );
    add("window-minimise", Box::new(|w| in_front(w).minimize()));
    add(
        "window-zoom",
        Box::new(|w| {
            let w = in_front(w);
            if w.is_maximized() { w.unmaximize() } else { w.maximize() }
        }),
    );
    add(
        "help",
        Box::new(|w| {
            gtk::UriLauncher::new(HELP).launch(Some(w), gio::Cancellable::NONE, |r| {
                if let Err(e) = r {
                    tracing::warn!(error = %e, "could not open the help");
                }
            });
        }),
    );
    show(app.upcast_ref());
    changed();
}

fn show(app: &gtk::Application) {
    let on = KEYS.get();
    app.set_menubar(Some(&model(|c| shortcuts::menu_key(c).filter(|_| on))));
    #[cfg(target_os = "macos")]
    crate::macos::finish_menus();
}

/// Turns the keys of the menus on or off, and reads them again.
pub fn set_keys(on: bool) {
    KEYS.set(on);
    let app = gio::Application::default().and_downcast::<gtk::Application>();
    if let Some(app) = app.filter(|a| a.is_registered()) {
        show(&app);
    }
}

/// Enables only what can be run now. It is done once, however many changes there are in a row.
pub fn changed() {
    if WAITING.replace(true) {
        return;
    }
    glib::idle_add_local_once(|| {
        WAITING.set(false);
        let app = gio::Application::default().and_downcast::<gtk::Application>();
        let Some(app) = app else { return };
        let dialog = window(&app).is_some_and(|w| w.visible_dialog().is_some());
        for info in COMMANDS.iter().filter(|i| i.scope != Scope::Menu) {
            let action = action_of(info.command).and_then(|a| app.lookup_action(&a));
            if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
                action.set_enabled(shortcuts::is_available(info.command, dialog));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_command_is_in_a_menu_once() {
        let mut seen = HashSet::new();
        for item in MENUS.iter().flat_map(|(_, sections)| sections.iter().copied().flatten()) {
            if let Command(c) | Named(_, c) = item {
                assert!(seen.insert(action_of(*c).unwrap()), "{c:?} twice");
            }
        }
        let missing: Vec<_> = COMMANDS
            .iter()
            .filter(|i| !seen.contains(&action_of(i.command).unwrap()))
            .map(|i| i.id)
            .filter(|id| !id.starts_with("news-") && !id.starts_with("mail-label-"))
            .collect();
        // The first two are in the menu of the application.
        assert_eq!(missing, ["preferences", "quit", "mail-select"]);
    }

    #[test]
    fn the_items_have_their_text_and_key() {
        let bar = model(|c| (c == Command::New).then(|| "<Meta>n".to_string()));
        assert_eq!(bar.n_items() as usize, MENUS.len());
        let file = bar.item_link(0, "submenu").unwrap();
        let first = file.item_link(0, "section").unwrap();
        let text = |name| first.item_attribute_value(0, name, None).unwrap().get::<String>();
        assert_eq!(text("action").as_deref(), Some("app.run-new"));
        assert_eq!(text("accel").as_deref(), Some("<Meta>n"));
        let second = file.item_link(1, "section").unwrap();
        assert!(second.item_attribute_value(0, "accel", None).is_none());
    }
}
