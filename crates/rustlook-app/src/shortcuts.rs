// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard shortcuts: the list of commands, their default keys and how they are run.
//!
//! The keys can be changed in Preferences → Keyboard (`keyboard_prefs.rs`) and apply right
//! away. Only the changes are saved, in `[keyboard.shortcuts]`.
//!
//! - Commands of the main menu are `app.*` actions with an accelerator, so the menu shows it.
//! - The rest go to the visible view, which says what it does with each command ([`on`]).
//! - A key without Ctrl, Alt or similar only works in the message or news list ([`on_list`]),
//!   so that it never gets in the way of typing.

use Command::*;
use adw::prelude::*;
use gtk::gdk::{Key, KeyMatch, ModifierType as Mods};
use gtk::glib;
use rustlook_core::config::KeyboardConfig;
use rustlook_i18n::{msg, tr, trf};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Preferences,
    Accounts,
    Rules,
    Import,
    Export,
    Scheduled,
    Quit,
    ViewMail,
    ViewCalendar,
    ViewContacts,
    ViewTasks,
    ViewFeeds,
    ViewNotes,
    New,
    Refresh,
    Search,
    Reply,
    ReplyAll,
    Forward,
    Print,
    SavePdf,
    SaveAs,
    Archive,
    Snooze,
    Delete,
    ToggleRead,
    ToggleStar,
    Spam,
    NotSpam,
    /// Adds or removes the label with this number (1 to 9).
    Label(u8),
    ClearLabels,
    SelectMode,
    FeedStar,
    FeedUnread,
    FeedDelete,
    FeedWeb,
    FeedBrowser,
    Send,
    Attach,
    Bold,
    Italic,
    Underline,
    InsertLink,
}

/// Where a command works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Main menu: `app.*` actions.
    Menu,
    /// The whole main window.
    Window,
    /// The open message.
    Mail,
    /// The open news item.
    Feeds,
    /// The message being written.
    Compose,
}

impl Scope {
    /// Can the same key do different things in both?
    fn overlaps(self, other: Scope) -> bool {
        self == other || [self, other].iter().any(|s| matches!(s, Scope::Menu | Scope::Window))
    }

    /// In the lists a single letter is enough; elsewhere it would get in the way of typing.
    fn plain_keys(self) -> bool {
        matches!(self, Scope::Mail | Scope::Feeds)
    }
}

pub struct Info {
    pub command: Command,
    pub icon: &'static str,
    /// Name in `config.toml`.
    pub id: &'static str,
    pub scope: Scope,
    title: &'static str,
    /// Default key, as written by `gtk::accelerator_name`. Empty: none.
    pub default: &'static str,
}

impl Info {
    pub fn title(&self) -> String {
        match self.command {
            Label(n) => trf!("Label {n}", n = n),
            _ => tr(self.title).to_string(),
        }
    }
}

const fn info(
    command: Command,
    icon: &'static str,
    id: &'static str,
    scope: Scope,
    title: &'static str,
    default: &'static str,
) -> Info {
    Info { command, icon, id, scope, title, default }
}

/// Every command, in the order shown in Preferences.
pub static COMMANDS: &[Info] = &[
    info(
        ViewMail,
        "mail-unread-symbolic",
        "view-mail",
        Scope::Window,
        msg!("Go to Mail"),
        "<Control>1",
    ),
    info(
        ViewCalendar,
        "x-office-calendar-symbolic",
        "view-calendar",
        Scope::Window,
        msg!("Go to Calendar"),
        "<Control>2",
    ),
    info(
        ViewContacts,
        "x-office-address-book-symbolic",
        "view-contacts",
        Scope::Window,
        msg!("Go to Contacts"),
        "<Control>3",
    ),
    info(
        ViewTasks,
        "object-select-symbolic",
        "view-tasks",
        Scope::Window,
        msg!("Go to Tasks"),
        "<Control>4",
    ),
    info(
        ViewFeeds,
        "application-rss+xml-symbolic",
        "view-news",
        Scope::Window,
        msg!("Go to News"),
        "<Control>5",
    ),
    info(
        ViewNotes,
        crate::notes_view::ICON,
        "view-notes",
        Scope::Window,
        msg!("Go to Notes"),
        "<Control>6",
    ),
    info(
        New,
        "list-add-symbolic",
        "new",
        Scope::Window,
        msg!("New (message, event, contact, task, note or feed)"),
        "<Control>n",
    ),
    info(
        Refresh,
        "view-refresh-symbolic",
        "refresh",
        Scope::Window,
        msg!("Sync the current view"),
        "F5",
    ),
    info(Search, "system-search-symbolic", "search", Scope::Window, msg!("Search"), "<Control>f"),
    info(
        Preferences,
        "preferences-system-symbolic",
        "preferences",
        Scope::Menu,
        msg!("Preferences"),
        "<Control>comma",
    ),
    info(Accounts, "system-users-symbolic", "accounts", Scope::Menu, msg!("Accounts"), ""),
    info(Rules, "view-list-bullet-symbolic", "rules", Scope::Menu, msg!("Rules"), ""),
    info(Import, "document-open-symbolic", "import", Scope::Menu, msg!("Import mail…"), ""),
    info(Export, crate::exporter::ICON, "export", Scope::Menu, msg!("Export mail…"), ""),
    info(
        Scheduled,
        "alarm-symbolic",
        "scheduled",
        Scope::Menu,
        msg!("Scheduled and follow-up"),
        "",
    ),
    info(Quit, "application-exit-symbolic", "quit", Scope::Menu, msg!("Quit"), "<Control>q"),
    info(
        Reply,
        "mail-reply-sender-symbolic",
        "mail-reply",
        Scope::Mail,
        msg!("Reply"),
        "<Control>r",
    ),
    info(
        ReplyAll,
        "mail-reply-all-symbolic",
        "mail-reply-all",
        Scope::Mail,
        msg!("Reply to all"),
        "<Shift><Control>r",
    ),
    info(
        Forward,
        "mail-forward-symbolic",
        "mail-forward",
        Scope::Mail,
        msg!("Forward"),
        "<Control>l",
    ),
    info(Print, "document-print-symbolic", "mail-print", Scope::Mail, msg!("Print"), "<Control>p"),
    info(SavePdf, "document-save-symbolic", "mail-pdf", Scope::Mail, msg!("Save as PDF"), ""),
    info(
        SaveAs,
        crate::exporter::ICON,
        "mail-save-as",
        Scope::Mail,
        msg!("Save as message, or export the selected ones"),
        "<Shift><Control>s",
    ),
    info(
        Archive,
        "folder-download-symbolic",
        "mail-archive",
        Scope::Mail,
        msg!("Archive message"),
        "a",
    ),
    info(Snooze, crate::snooze::ICON, "mail-snooze", Scope::Mail, msg!("Snooze"), "b"),
    info(Delete, "user-trash-symbolic", "mail-delete", Scope::Mail, msg!("Delete"), "Delete"),
    info(
        ToggleRead,
        "mail-read-symbolic",
        "mail-read",
        Scope::Mail,
        msg!("Mark as read or unread"),
        "m",
    ),
    info(ToggleStar, "starred-symbolic", "mail-star", Scope::Mail, msg!("Star or unstar"), "s"),
    info(Spam, "mail-mark-junk-symbolic", "mail-spam", Scope::Mail, msg!("Spam"), "j"),
    info(
        NotSpam,
        "mail-mark-notjunk-symbolic",
        "mail-not-spam",
        Scope::Mail,
        msg!("Not spam"),
        "<Shift>j",
    ),
    info(Label(1), "user-bookmarks-symbolic", "mail-label-1", Scope::Mail, "", "1"),
    info(Label(2), "user-bookmarks-symbolic", "mail-label-2", Scope::Mail, "", "2"),
    info(Label(3), "user-bookmarks-symbolic", "mail-label-3", Scope::Mail, "", "3"),
    info(Label(4), "user-bookmarks-symbolic", "mail-label-4", Scope::Mail, "", "4"),
    info(Label(5), "user-bookmarks-symbolic", "mail-label-5", Scope::Mail, "", "5"),
    info(Label(6), "user-bookmarks-symbolic", "mail-label-6", Scope::Mail, "", "6"),
    info(Label(7), "user-bookmarks-symbolic", "mail-label-7", Scope::Mail, "", "7"),
    info(Label(8), "user-bookmarks-symbolic", "mail-label-8", Scope::Mail, "", "8"),
    info(Label(9), "user-bookmarks-symbolic", "mail-label-9", Scope::Mail, "", "9"),
    info(
        ClearLabels,
        "edit-clear-symbolic",
        "mail-label-none",
        Scope::Mail,
        msg!("Remove all labels"),
        "0",
    ),
    info(
        SelectMode,
        "selection-mode-symbolic",
        "mail-select",
        Scope::Mail,
        msg!("Select messages"),
        "x",
    ),
    info(FeedStar, "starred-symbolic", "news-star", Scope::Feeds, msg!("Star or unstar"), "s"),
    info(
        FeedUnread,
        "mail-unread-symbolic",
        "news-unread",
        Scope::Feeds,
        msg!("Mark as unread"),
        "u",
    ),
    info(FeedDelete, "user-trash-symbolic", "news-delete", Scope::Feeds, msg!("Delete"), "Delete"),
    info(
        FeedWeb,
        "web-browser-symbolic",
        "news-web",
        Scope::Feeds,
        msg!("Switch between summary and web page"),
        "w",
    ),
    info(
        FeedBrowser,
        "adw-external-link-symbolic",
        "news-browser",
        Scope::Feeds,
        msg!("Open in the browser"),
        "Return",
    ),
    info(
        Send,
        "mail-send-symbolic",
        "compose-send",
        Scope::Compose,
        msg!("Send"),
        "<Control>Return",
    ),
    info(
        Attach,
        "mail-attachment-symbolic",
        "compose-attach",
        Scope::Compose,
        msg!("Attach files"),
        "<Shift><Control>a",
    ),
    info(
        Bold,
        "format-text-bold-symbolic",
        "compose-bold",
        Scope::Compose,
        msg!("Bold"),
        "<Control>b",
    ),
    info(
        Italic,
        "format-text-italic-symbolic",
        "compose-italic",
        Scope::Compose,
        msg!("Italic"),
        "<Control>i",
    ),
    info(
        Underline,
        "format-text-underline-symbolic",
        "compose-underline",
        Scope::Compose,
        msg!("Underline"),
        "<Control>u",
    ),
    info(
        InsertLink,
        "insert-link-symbolic",
        "compose-link",
        Scope::Compose,
        msg!("Insert link"),
        "<Control>k",
    ),
];

/// The key of a command in the given settings (empty: none).
pub fn accel<'a>(c: &'a KeyboardConfig, i: &'a Info) -> &'a str {
    c.shortcuts.get(i.id).map(String::as_str).unwrap_or(i.default)
}

/// Changes the key of a command; the default ones are not saved.
pub fn set_accel(c: &mut KeyboardConfig, i: &Info, accel: &str) {
    if accel == i.default {
        c.shortcuts.remove(i.id);
    } else {
        c.shortcuts.insert(i.id.into(), accel.into());
    }
}

/// Another command that already uses that key where `i` works.
pub fn conflict(c: &KeyboardConfig, i: &Info, wanted: &str) -> Option<&'static Info> {
    if wanted.is_empty() {
        return None;
    }
    COMMANDS
        .iter()
        .find(|o| o.command != i.command && o.scope.overlaps(i.scope) && accel(c, o) == wanted)
}

const MODIFIERS: Mods = Mods::CONTROL_MASK
    .union(Mods::SHIFT_MASK)
    .union(Mods::ALT_MASK)
    .union(Mods::SUPER_MASK)
    .union(Mods::HYPER_MASK)
    .union(Mods::META_MASK);

/// Same key whatever Caps Lock says, on the keypad or not.
pub fn normalize(key: Key, mods: Mods) -> (Key, Mods) {
    let key = match key {
        Key::KP_Enter | Key::ISO_Enter => Key::Return,
        Key::KP_Delete => Key::Delete,
        Key::KP_0 => Key::_0,
        Key::KP_1 => Key::_1,
        Key::KP_2 => Key::_2,
        Key::KP_3 => Key::_3,
        Key::KP_4 => Key::_4,
        Key::KP_5 => Key::_5,
        Key::KP_6 => Key::_6,
        Key::KP_7 => Key::_7,
        Key::KP_8 => Key::_8,
        Key::KP_9 => Key::_9,
        k => k.to_lower(),
    };
    (key, mods & MODIFIERS)
}

fn is_function_key(key: Key) -> bool {
    key.name().is_some_and(|n| n.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok()))
}

/// Does it work anywhere in the window, without getting in the way of typing?
fn works_anywhere(key: Key, mods: Mods) -> bool {
    mods.intersects(MODIFIERS.difference(Mods::SHIFT_MASK)) || is_function_key(key)
}

/// Why a key cannot be used in that scope (already normalised).
pub fn rejection(scope: Scope, key: Key, mods: Mods) -> Option<&'static str> {
    let editing = [Key::a, Key::c, Key::v, Key::x, Key::z];
    if mods == Mods::CONTROL_MASK && editing.contains(&key) {
        return Some(tr("That key is used to edit text."));
    }
    if works_anywhere(key, mods) {
        return None;
    }
    if !scope.plain_keys() {
        return Some(tr("Combine it with Ctrl or Alt, or use a function key."));
    }
    let moving = [
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Home,
        Key::End,
        Key::Page_Up,
        Key::Page_Down,
        Key::Tab,
        Key::ISO_Left_Tab,
        Key::space,
        Key::Escape,
    ];
    if moving.contains(&key) || (key == Key::Return && scope == Scope::Mail) {
        return Some(tr("That key is used to move around the list."));
    }
    None
}

type Handler = Rc<dyn Fn(Command) -> bool>;
type Text = Rc<dyn Fn() -> String>;

#[derive(Default)]
struct State {
    keys: Vec<(Command, Scope, Key, Mods)>,
    /// What each view does with the commands.
    handlers: Vec<(glib::WeakRef<gtk::Widget>, Handler)>,
    /// Tooltips that mention a key.
    tooltips: Vec<(glib::WeakRef<gtk::Widget>, Text)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Uses these keys from now on, also in the open views.
pub fn apply(c: &KeyboardConfig) {
    let keys = COMMANDS
        .iter()
        .filter_map(|i| {
            let text = accel(c, i);
            let (key, mods) = gtk::accelerator_parse(text)
                .filter(|(k, _)| *k != Key::VoidSymbol)
                .map(|(k, m)| normalize(k, m))
                .filter(|(k, m)| rejection(i.scope, *k, *m).is_none())
                .or_else(|| {
                    if !text.is_empty() {
                        tracing::warn!(command = i.id, key = text, "shortcut ignored");
                    }
                    None
                })?;
            Some((i.command, i.scope, key, mods))
        })
        .collect();
    STATE.with(|s| s.borrow_mut().keys = keys);
    set_menu_accels(true);
    refresh_tooltips();
}

/// Turns the main menu's keys on or off (off while a new key is being read).
pub fn set_menu_accels(on: bool) {
    let app = gtk::gio::Application::default().and_downcast::<gtk::Application>();
    let Some(app) = app else { return };
    for i in COMMANDS.iter().filter(|i| i.scope == Scope::Menu) {
        let key = key_of(i.command).filter(|_| on).map(|(k, m)| gtk::accelerator_name(k, m));
        let accels: Vec<&str> = key.iter().map(|k| k.as_str()).collect();
        app.set_accels_for_action(&format!("app.{}", i.id), &accels);
    }
}

fn key_of(command: Command) -> Option<(Key, Mods)> {
    STATE.with(|s| s.borrow().keys.iter().find(|k| k.0 == command).map(|k| (k.2, k.3)))
}

/// Text of the key of a command, as people read it ("Ctrl+F").
pub fn label(command: Command) -> Option<String> {
    key_of(command).map(|(k, m)| gtk::accelerator_get_label(k, m).to_string())
}

/// Shows `text` and the key of `command` as the tooltip of `widget`.
pub fn tooltip(widget: &impl IsA<gtk::Widget>, text: &'static str, command: Command) {
    tooltip_with(widget, move || match label(command) {
        Some(key) => format!("{text} ({key})"),
        None => text.to_string(),
    });
}

/// Tooltip that is written again when the keys change.
pub fn tooltip_with(widget: &impl IsA<gtk::Widget>, text: impl Fn() -> String + 'static) {
    let widget = widget.upcast_ref::<gtk::Widget>();
    widget.set_tooltip_text(Some(&text()));
    STATE.with(|s| {
        let list = &mut s.borrow_mut().tooltips;
        list.retain(|(w, _)| w.upgrade().is_some_and(|w| w != *widget));
        list.push((widget.downgrade(), Rc::new(text)));
    });
}

fn refresh_tooltips() {
    let list = STATE.with(|s| s.borrow().tooltips.clone());
    for (widget, text) in list {
        if let Some(w) = widget.upgrade() {
            w.set_tooltip_text(Some(&text()));
        }
    }
}

/// Says what `view` does with the commands while it is visible. `f` returns whether it did
/// something.
pub fn on(view: &impl IsA<gtk::Widget>, f: impl Fn(Command) -> bool + 'static) {
    STATE.with(|s| {
        let list = &mut s.borrow_mut().handlers;
        list.retain(|(w, _)| w.upgrade().is_some());
        list.push((view.upcast_ref::<gtk::Widget>().downgrade(), Rc::new(f)));
    });
}

/// Presses a button, if it can be pressed.
pub fn press(button: &impl IsA<gtk::Button>) -> bool {
    let button = button.upcast_ref::<gtk::Button>();
    let can = button.is_sensitive() && button.is_visible();
    if can {
        button.emit_clicked();
    }
    can
}

fn run(command: Command) -> bool {
    let list = STATE.with(|s| s.borrow().handlers.clone());
    list.iter().any(|(w, f)| w.upgrade().is_some_and(|w| w.is_mapped()) && f(command))
}

/// Commands of the pressed key, among those accepted by `filter`.
fn pressed(
    keys: &gtk::EventControllerKey,
    key: Key,
    mods: Mods,
    filter: impl Fn(Scope, Key, Mods) -> bool,
) -> Vec<Command> {
    let all: Vec<_> = STATE.with(|s| {
        s.borrow().keys.iter().filter(|(_, sc, k, m)| filter(*sc, *k, *m)).copied().collect()
    });
    let wanted = normalize(key, mods);
    let exact: Vec<_> = all.iter().filter(|(_, _, k, m)| (*k, *m) == wanted).map(|k| k.0).collect();
    if !exact.is_empty() {
        return exact;
    }
    // Same key in another keyboard layout (Ctrl+1 on a French keyboard, letters on a Greek one).
    let Some(event) = keys.current_event() else { return Vec::new() };
    all.iter()
        .filter(|(_, _, k, m)| {
            gtk::KeyvalTrigger::new(*k, *m).trigger(&event, false) != KeyMatch::None
        })
        .map(|k| k.0)
        .collect()
}

fn stop_if(done: bool) -> glib::Propagation {
    if done { glib::Propagation::Stop } else { glib::Propagation::Proceed }
}

/// Keys that work anywhere in the main window.
pub fn install(window: &adw::ApplicationWindow) {
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |c, key, _, mods| {
        // An open dialog covers the view.
        if weak.upgrade().is_none_or(|w| w.visible_dialog().is_some()) {
            return glib::Propagation::Proceed;
        }
        let found = pressed(c, key, mods, |scope, k, m| match scope {
            Scope::Menu | Scope::Compose => false,
            Scope::Window => true,
            Scope::Mail | Scope::Feeds => works_anywhere(k, m),
        });
        stop_if(found.into_iter().any(run))
    });
    window.add_controller(keys);
}

/// Runs the command of a key pressed in the web view of a message, which GTK does not see.
#[cfg(not(target_os = "linux"))]
pub fn run_key(key: Key, mods: Mods) -> bool {
    let wanted = normalize(key, mods);
    let found: Vec<_> = STATE.with(|s| {
        let all = &s.borrow().keys;
        all.iter()
            .filter(|(_, scope, k, m)| *scope != Scope::Compose && works_anywhere(*k, *m))
            .filter(|(_, _, k, m)| (*k, *m) == wanted)
            .map(|k| (k.0, k.1))
            .collect()
    });
    found.into_iter().any(|(command, scope)| {
        if scope != Scope::Menu {
            return run(command);
        }
        let app = gtk::gio::Application::default();
        let info = COMMANDS.iter().find(|i| i.command == command);
        let (Some(app), Some(info)) = (app, info) else { return false };
        app.activate_action(info.id, None);
        true
    })
}

/// Keys of the open message or news item, with the focus on its list.
pub fn on_list(list: &gtk::ListBox, scope: Scope) {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |c, key, _, mods| {
        stop_if(pressed(c, key, mods, |s, _, _| s == scope).into_iter().any(run))
    });
    list.add_controller(keys);
}

/// Keys of the composer: before the text, which takes Enter for itself.
pub fn on_compose(dialog: &adw::Dialog, f: impl Fn(Command) -> bool + 'static) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |c, key, _, mods| {
        stop_if(pressed(c, key, mods, |s, _, _| s == Scope::Compose).into_iter().any(&f))
    });
    dialog.add_controller(keys);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(id: &str) -> &'static Info {
        COMMANDS.iter().find(|i| i.id == id).unwrap()
    }

    #[test]
    fn defaults_do_not_clash() {
        let c = KeyboardConfig::default();
        for (n, i) in COMMANDS.iter().enumerate() {
            assert!(COMMANDS[n + 1..].iter().all(|o| o.id != i.id), "{} twice", i.id);
            let other = conflict(&c, i, i.default).map(|o| o.id);
            assert_eq!(other, None, "{} uses {}", i.id, i.default);
        }
    }

    #[test]
    fn only_changes_are_saved() {
        let mut c = KeyboardConfig::default();
        let reply = get("mail-reply");
        set_accel(&mut c, reply, "r");
        assert_eq!(accel(&c, reply), "r");
        set_accel(&mut c, reply, "");
        assert_eq!((accel(&c, reply), c.shortcuts.len()), ("", 1));
        set_accel(&mut c, reply, reply.default);
        assert_eq!(c, KeyboardConfig::default());
    }

    #[test]
    fn conflicts_depend_on_the_place() {
        let mut c = KeyboardConfig::default();
        let id = |c: &KeyboardConfig, i, a| conflict(c, get(i), a).map(|o| o.id);
        // S stars both in mail and in news: they are never on screen at the same time.
        assert_eq!(id(&c, "mail-star", "s"), None);
        assert_eq!(id(&c, "mail-reply", "s"), Some("mail-star"));
        assert_eq!(id(&c, "news-web", "<Control>f"), Some("search"));
        assert_eq!(id(&c, "accounts", ""), None);
        set_accel(&mut c, get("search"), "F3");
        assert_eq!(id(&c, "news-web", "<Control>f"), None);
    }

    #[test]
    fn keys_that_cannot_be_used() {
        let ctrl = Mods::CONTROL_MASK;
        assert!(rejection(Scope::Mail, Key::r, Mods::empty()).is_none());
        assert!(rejection(Scope::Window, Key::r, Mods::empty()).is_some());
        assert!(rejection(Scope::Window, Key::r, Mods::SHIFT_MASK).is_some());
        assert!(rejection(Scope::Window, Key::r, ctrl).is_none());
        assert!(rejection(Scope::Window, Key::F9, Mods::empty()).is_none());
        assert!(rejection(Scope::Compose, Key::v, ctrl).is_some());
        assert!(rejection(Scope::Mail, Key::Down, Mods::empty()).is_some());
        assert!(rejection(Scope::Mail, Key::Return, Mods::empty()).is_some());
        assert!(rejection(Scope::Feeds, Key::Return, Mods::empty()).is_none());
    }

    #[test]
    fn caps_lock_and_keypad() {
        assert_eq!(normalize(Key::J, Mods::LOCK_MASK), (Key::j, Mods::empty()));
        assert_eq!(normalize(Key::J, Mods::SHIFT_MASK), (Key::j, Mods::SHIFT_MASK));
        assert_eq!(normalize(Key::KP_3, Mods::empty()), (Key::_3, Mods::empty()));
    }
}
