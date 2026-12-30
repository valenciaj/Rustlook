// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard shortcuts: the list of commands, their default keys and how they are run.
//!
//! The keys can be changed in Preferences → Keyboard (`keyboard_prefs.rs`) and apply right
//! away. Only the changes are saved, in `[keyboard.shortcuts]`.
//!
//! - Commands of the main menu are `app.*` actions, with an accelerator if it is a single key.
//! - The rest go to the visible view, which says what it does with each command ([`on`]).
//! - A shortcut is one key or two in a row (`g i`), written with a space in between.
//! - A key without Ctrl, Alt or similar never works while typing ([`typing`]).
//! - The command palette (`palette.rs`) offers every command of this list by itself.
//! - On a Mac, Cmd does what Ctrl does elsewhere ([`from_settings`]), and the commands are also in
//!   the menu bar (`menubar.rs`).

use Command::*;
use adw::prelude::*;
use gtk::gdk::{Key, KeyMatch, ModifierType as Mods};
use gtk::glib;
use rustlook_core::FolderRole;
use rustlook_core::config::KeyboardConfig;
use rustlook_i18n::{msg, tr, trf};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Palette,
    Preferences,
    Shortcuts,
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
    /// Opens the folder with this role.
    GoTo(FolderRole),
    New,
    Refresh,
    Search,
    Reply,
    ReplyAll,
    Forward,
    Print,
    SavePdf,
    SaveAs,
    NextMessage,
    PreviousMessage,
    Archive,
    Snooze,
    MoveTo,
    LabelMenu,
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

    /// Is a single letter enough? Not in the composer, where it would be typed.
    fn plain_keys(self) -> bool {
        self != Scope::Compose
    }
}

pub struct Info {
    pub command: Command,
    pub icon: &'static str,
    /// Name in `config.toml`.
    pub id: &'static str,
    pub scope: Scope,
    title: &'static str,
    /// Default key, as written by `gtk::accelerator_name`, or two with a space in between.
    /// Empty: none.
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

const MAC: bool = cfg!(target_os = "macos");

/// The key of most shortcuts.
const PRIMARY: Mods = if MAC { Mods::META_MASK } else { Mods::CONTROL_MASK };

/// Every command, in the order shown in Preferences.
pub static COMMANDS: &[Info] = &[
    info(
        Palette,
        "utilities-terminal-symbolic",
        "palette",
        Scope::Menu,
        msg!("Command palette"),
        "<Shift><Control>p",
    ),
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
        GoTo(FolderRole::Inbox),
        "mail-unread-symbolic",
        "go-inbox",
        Scope::Window,
        msg!("Go to Inbox"),
        "g i",
    ),
    info(
        GoTo(FolderRole::Sent),
        "mail-send-symbolic",
        "go-sent",
        Scope::Window,
        msg!("Go to Sent"),
        "g t",
    ),
    info(
        GoTo(FolderRole::Drafts),
        "document-edit-symbolic",
        "go-drafts",
        Scope::Window,
        msg!("Go to Drafts"),
        "g d",
    ),
    info(
        GoTo(FolderRole::Archive),
        "folder-download-symbolic",
        "go-archive",
        Scope::Window,
        msg!("Go to Archive"),
        "g a",
    ),
    info(
        GoTo(FolderRole::Junk),
        "mail-mark-junk-symbolic",
        "go-junk",
        Scope::Window,
        msg!("Go to Junk"),
        "g j",
    ),
    info(
        GoTo(FolderRole::Trash),
        "user-trash-symbolic",
        "go-trash",
        Scope::Window,
        msg!("Go to Trash"),
        "g b",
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
        // On a Mac, F5 belongs to the system.
        if MAC { "<Shift><Control>n" } else { "F5" },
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
    info(
        Shortcuts,
        "input-keyboard-symbolic",
        "shortcuts",
        Scope::Menu,
        msg!("Keyboard shortcuts"),
        if MAC { "<Control>slash" } else { "<Control>F1" },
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
    info(NextMessage, "go-down-symbolic", "mail-next", Scope::Mail, msg!("Next message"), "n"),
    info(
        PreviousMessage,
        "go-up-symbolic",
        "mail-previous",
        Scope::Mail,
        msg!("Previous message"),
        "p",
    ),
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
    info(MoveTo, "folder-symbolic", "mail-move", Scope::Mail, msg!("Move to…"), "v"),
    info(LabelMenu, "user-bookmarks-symbolic", "mail-labels", Scope::Mail, msg!("Labels"), "l"),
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

/// Information about a command.
pub fn info_of(command: Command) -> Option<&'static Info> {
    COMMANDS.iter().find(|i| i.command == command)
}

/// Same shortcut, or one is the beginning of the other: then only one could work.
fn clash(a: &str, b: &str) -> bool {
    // Two ways of writing Cmd.
    let same = |a: &str, b: &str| {
        a == b || (MAC && a.replace("<Meta>", "<Control>") == b.replace("<Meta>", "<Control>"))
    };
    !a.is_empty() && !b.is_empty() && a.split(' ').zip(b.split(' ')).all(|(a, b)| same(a, b))
}

/// The shortcut of a command in the given settings (empty: none). A default one gives way to
/// those the user chose.
pub fn accel<'a>(c: &'a KeyboardConfig, i: &'a Info) -> &'a str {
    if let Some(chosen) = c.shortcuts.get(i.id) {
        return chosen;
    }
    let taken = COMMANDS.iter().any(|o| {
        o.command != i.command
            && o.scope.overlaps(i.scope)
            && c.shortcuts.get(o.id).is_some_and(|k| clash(k, i.default))
    });
    if taken { "" } else { i.default }
}

/// Changes the key of a command; the default ones are not saved.
pub fn set_accel(c: &mut KeyboardConfig, i: &Info, accel: &str) {
    if accel == i.default {
        c.shortcuts.remove(i.id);
    } else {
        c.shortcuts.insert(i.id.into(), accel.into());
    }
}

/// Other commands that would stop working if `i` used that shortcut.
pub fn conflicts(c: &KeyboardConfig, i: &Info, wanted: &str) -> Vec<&'static Info> {
    COMMANDS
        .iter()
        .filter(|o| o.command != i.command && o.scope.overlaps(i.scope))
        .filter(|o| clash(accel(c, o), wanted))
        .collect()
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

/// Does it work even while typing, without getting in the way of typing?
fn works_anywhere(key: Key, mods: Mods) -> bool {
    mods.intersects(MODIFIERS.difference(Mods::SHIFT_MASK)) || is_function_key(key)
}

/// Why a key cannot be used in that scope (already normalised).
pub fn rejection(scope: Scope, key: Key, mods: Mods) -> Option<&'static str> {
    let editing = [Key::a, Key::c, Key::v, Key::x, Key::z];
    if mods == PRIMARY && editing.contains(&key) {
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

/// A key with its modifiers, normalised.
pub type Step = (Key, Mods);

/// Modifiers written in the settings, as the keyboard gives them.
///
/// The settings can be shared between computers, so in them Cmd is `<Control>` and the Ctrl of a
/// Mac is `<Super>`, a key that Macs do not have. `<Meta>` is also Cmd.
fn from_settings(mods: Mods, mac: bool) -> Mods {
    if !mac {
        return mods;
    }
    let mut real = mods.difference(Mods::CONTROL_MASK | Mods::SUPER_MASK);
    real.set(Mods::META_MASK, mods.intersects(Mods::CONTROL_MASK | Mods::META_MASK));
    real.set(Mods::CONTROL_MASK, mods.contains(Mods::SUPER_MASK));
    real
}

/// The opposite of [`from_settings`].
fn to_settings(mods: Mods, mac: bool) -> Mods {
    if !mac {
        return mods;
    }
    let mut written = mods.difference(Mods::CONTROL_MASK | Mods::META_MASK);
    written.set(Mods::CONTROL_MASK, mods.contains(Mods::META_MASK));
    written.set(Mods::SUPER_MASK, mods.contains(Mods::CONTROL_MASK));
    written
}

/// Reads a shortcut of the settings: one key, or two with a space in between.
fn parse(text: &str) -> Option<Vec<Step>> {
    let steps: Option<Vec<Step>> = text
        .split_whitespace()
        .map(|t| {
            gtk::accelerator_parse(t)
                .filter(|(k, _)| *k != Key::VoidSymbol)
                .map(|(k, m)| normalize(k, from_settings(m, MAC)))
        })
        .collect();
    steps.filter(|s| (1..=2).contains(&s.len()))
}

/// How a shortcut is written in the settings.
pub fn write(steps: &[Step]) -> String {
    let name = |(k, m): &Step| gtk::accelerator_name(*k, to_settings(*m, MAC));
    steps.iter().map(name).collect::<Vec<_>>().join(" ")
}

/// A shortcut of the settings as `gtk::ShortcutLabel` wants it.
pub fn display(accel: &str) -> String {
    let steps = parse(accel).unwrap_or_default();
    let steps: Vec<_> = steps.iter().map(|(k, m)| gtk::accelerator_name(*k, *m)).collect();
    steps.join("+")
}

fn read(steps: &[Step]) -> String {
    let steps: Vec<_> = steps.iter().map(|(k, m)| gtk::accelerator_get_label(*k, *m)).collect();
    steps.join(" ")
}

/// A shortcut of the settings, as people read it ("Ctrl+F", "G I").
pub fn readable(accel: &str) -> String {
    parse(accel).map(|s| read(&s)).unwrap_or_default()
}

/// Can `steps` be used in that scope?
fn usable(scope: Scope, steps: &[Step]) -> bool {
    (steps.len() == 1 || scope.plain_keys())
        && steps.iter().all(|(k, m)| rejection(scope, *k, *m).is_none())
}

#[derive(Clone)]
struct Bound {
    command: Command,
    scope: Scope,
    steps: Vec<Step>,
}

impl Bound {
    /// Does its first key work even while typing?
    fn anywhere(&self) -> bool {
        works_anywhere(self.steps[0].0, self.steps[0].1)
    }

    /// GTK runs it, as the accelerator of an action. It would take single letters from the text.
    fn is_accel(&self) -> bool {
        self.scope == Scope::Menu && self.menu_key().is_some()
    }

    /// Its key as GTK writes it, if it can be in a menu: there it works even while typing.
    fn menu_key(&self) -> Option<String> {
        let (key, mods) = self.steps[0];
        (self.steps.len() == 1 && self.anywhere())
            .then(|| gtk::accelerator_name(key, mods).to_string())
    }
}

type Handler = Rc<dyn Fn(Command) -> bool>;
type Text = Rc<dyn Fn() -> String>;
/// Shows how a started shortcut can go on: `(key, command)`. Empty: nothing to show.
type Hint = Rc<dyn Fn(&[(String, String)])>;

#[derive(Default)]
struct State {
    keys: Vec<Bound>,
    /// What each view does with the commands.
    handlers: Vec<(glib::WeakRef<gtk::Widget>, Handler)>,
    /// Lists of messages and news, where the commands of their scope act.
    lists: Vec<(glib::WeakRef<gtk::ListBox>, Scope)>,
    /// Tooltips that mention a key.
    tooltips: Vec<(glib::WeakRef<gtk::Widget>, Text)>,
    /// Shortcuts whose first key has been pressed.
    pending: Vec<Bound>,
    timeout: Option<glib::SourceId>,
    hint: Option<Hint>,
    /// What each open composer does with its commands.
    composers: Vec<(glib::WeakRef<adw::Dialog>, Handler)>,
}

/// The keys or what can be run now have changed.
fn changed() {
    if MAC {
        crate::menubar::changed();
    }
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
            let steps = parse(text).filter(|s| usable(i.scope, s)).or_else(|| {
                if !text.is_empty() {
                    tracing::warn!(command = i.id, key = text, "shortcut ignored");
                }
                None
            })?;
            Some(Bound { command: i.command, scope: i.scope, steps })
        })
        .collect();
    STATE.with(|s| s.borrow_mut().keys = keys);
    set_menu_accels(true);
    refresh_tooltips();
    changed();
}

/// Turns the main menu's keys on or off (off while a new key is being read).
pub fn set_menu_accels(on: bool) {
    let app = gtk::gio::Application::default().and_downcast::<gtk::Application>();
    let Some(app) = app else { return };
    for i in COMMANDS.iter().filter(|i| i.scope == Scope::Menu) {
        let key = menu_key(i.command).filter(|_| on);
        let accels: Vec<&str> = key.iter().map(|k| k.as_str()).collect();
        app.set_accels_for_action(&format!("app.{}", i.id), &accels);
    }
    if MAC {
        crate::menubar::set_keys(on);
    }
}

/// Key to show and use in a menu, as GTK writes it.
pub fn menu_key(command: Command) -> Option<String> {
    bound(command)?.menu_key()
}

fn bound(command: Command) -> Option<Bound> {
    STATE.with(|s| s.borrow().keys.iter().find(|k| k.command == command).cloned())
}

/// The shortcut in use of a command, as in the settings.
pub fn current(command: Command) -> String {
    bound(command).map(|b| write(&b.steps)).unwrap_or_default()
}

/// Text of the shortcut of an `app.*` action of the list.
pub fn action_label(action: &str) -> Option<String> {
    let id = action.strip_prefix("app.")?;
    label(COMMANDS.iter().find(|i| i.scope == Scope::Menu && i.id == id)?.command)
}

/// Text of the key of a command, as people read it ("Ctrl+F").
pub fn label(command: Command) -> Option<String> {
    bound(command).map(|b| read(&b.steps))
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
    changed();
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

/// Runs a command wherever it belongs. Returns whether it did something.
pub fn run(command: Command) -> bool {
    if let Some(i) = info_of(command).filter(|i| i.scope == Scope::Menu) {
        let app = gtk::gio::Application::default();
        let app = app.filter(|a| a.is_action_enabled(i.id));
        if let Some(app) = &app {
            app.activate_action(i.id, None);
        }
        return app.is_some();
    }
    if let Some(i) = info_of(command).filter(|i| i.scope == Scope::Compose) {
        return composer().is_some_and(|f| f(i.command));
    }
    let list = STATE.with(|s| s.borrow().handlers.clone());
    list.iter().any(|(w, f)| w.upgrade().is_some_and(|w| w.is_mapped()) && f(command))
}

/// The composer in use: open and without another dialog on top.
fn composer() -> Option<Handler> {
    let list = STATE.with(|s| s.borrow().composers.clone());
    let on_top = |d: &adw::Dialog| {
        let window = d.root().and_downcast::<adw::ApplicationWindow>();
        window.and_then(|w| w.visible_dialog()).as_ref() == Some(d)
    };
    list.into_iter().find(|(d, _)| d.upgrade().is_some_and(|d| on_top(&d))).map(|(_, f)| f)
}

/// Can the command be run now? `dialog`: there is one open, which covers the views.
pub fn is_available(command: Command, dialog: bool) -> bool {
    match info_of(command).map(|i| i.scope) {
        None => false,
        Some(Scope::Menu) => true,
        Some(Scope::Compose) => composer().is_some(),
        Some(_) if dialog => false,
        Some(Scope::Window) => {
            STATE.with(|s| s.borrow().handlers.iter().any(|(w, _)| w.upgrade().is_some()))
        }
        Some(scope) => is_visible(scope),
    }
}

/// Is the view of these commands on screen?
pub fn is_visible(scope: Scope) -> bool {
    let list = |s| {
        STATE.with(|st| {
            let lists = &st.borrow().lists;
            lists.iter().any(|(w, l)| *l == s && w.upgrade().is_some_and(|w| w.is_mapped()))
        })
    };
    match scope {
        Scope::Menu | Scope::Window => true,
        Scope::Mail | Scope::Feeds => list(scope),
        Scope::Compose => composer().is_some(),
    }
}

/// Those of `keys` whose key number `step` is the one pressed.
fn pressed(
    c: &gtk::EventControllerKey,
    key: Key,
    mods: Mods,
    step: usize,
    keys: Vec<Bound>,
) -> Vec<Bound> {
    // Macs have no other Delete key without pressing two.
    let key = if MAC && key == Key::BackSpace { Key::Delete } else { key };
    let wanted = normalize(key, mods);
    if keys.iter().any(|b| b.steps[step] == wanted) {
        return keys.into_iter().filter(|b| b.steps[step] == wanted).collect();
    }
    // Same key in another keyboard layout (Ctrl+1 on a French keyboard, letters on a Greek one).
    let Some(event) = c.current_event() else { return Vec::new() };
    keys.into_iter()
        .filter(|b| {
            let (k, m) = b.steps[step];
            gtk::KeyvalTrigger::new(k, m).trigger(&event, false) != KeyMatch::None
        })
        .collect()
}

/// First key of a shortcut: runs it or, if there is more to it, waits for the second one.
fn first_key(
    c: &gtk::EventControllerKey,
    key: Key,
    mods: Mods,
    filter: impl Fn(&Bound) -> bool,
) -> glib::Propagation {
    let keys = STATE.with(|s| s.borrow().keys.iter().filter(|b| filter(b)).cloned().collect());
    let found = pressed(c, key, mods, 0, keys);
    let (single, longer): (Vec<_>, Vec<_>) = found.into_iter().partition(|b| b.steps.len() == 1);
    if HELD.get().is_some_and(|h| h.repeated) && single.iter().any(|b| once(b.command)) {
        return glib::Propagation::Stop;
    }
    if single.iter().any(|b| run(b.command)) {
        return glib::Propagation::Stop;
    }
    let wait = !longer.is_empty();
    if wait {
        set_pending(longer);
    }
    stop_if(wait)
}

/// The last key pressed and not yet released.
#[derive(Clone, Copy)]
struct Held {
    code: u32,
    at: Instant,
    repeated: bool,
}

thread_local!(static HELD: Cell<Option<Held>> = const { Cell::new(None) });

/// Longer than any delay before a key starts to repeat. The release may have gone to another
/// window: after this, it is another press.
const REPEAT: Duration = Duration::from_secs(1);

/// Commands that a key held down runs only once: the next message opens right away, so it would
/// empty the folder.
fn once(c: Command) -> bool {
    matches!(c, Command::Delete | Command::Archive | Command::Spam | Command::NotSpam)
}

/// Finds out whether a key is being held down. GTK does not say.
fn watch_held(window: &adw::ApplicationWindow) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(|_, _, code, _| {
        let repeated = HELD.get().is_some_and(|h| h.code == code && h.at.elapsed() < REPEAT);
        HELD.set(Some(Held { code, at: Instant::now(), repeated }));
        glib::Propagation::Proceed
    });
    keys.connect_key_released(|_, _, _, _| HELD.set(None));
    window.add_controller(keys);
}

/// How long the second key is waited for.
const WAIT: Duration = Duration::from_secs(3);

fn set_pending(keys: Vec<Bound>) {
    let options: Vec<_> = keys
        .iter()
        .filter_map(|b| Some((write(&b.steps[1..]), info_of(b.command)?.title())))
        .collect();
    let timeout = (!keys.is_empty()).then(|| {
        glib::timeout_add_local_once(WAIT, || {
            // It has already run: it must not be removed.
            STATE.with(|s| s.borrow_mut().timeout = None);
            set_pending(Vec::new());
        })
    });
    let (old, hint) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.pending = keys;
        (std::mem::replace(&mut s.timeout, timeout), s.hint.clone())
    });
    if let Some(old) = old {
        old.remove();
    }
    if let Some(hint) = hint {
        hint(&options);
    }
}

/// Says who shows how a started shortcut can go on.
pub fn on_pending(f: impl Fn(&[(String, String)]) + 'static) {
    STATE.with(|s| s.borrow_mut().hint = Some(Rc::new(f)));
}

fn stop_if(done: bool) -> glib::Propagation {
    if done { glib::Propagation::Stop } else { glib::Propagation::Proceed }
}

/// Would a letter be typed, or is there a menu open?
fn typing(focus: &gtk::Widget) -> bool {
    let text = focus.downcast_ref::<gtk::TextView>().is_some_and(|t| t.is_editable());
    let entry = focus.downcast_ref::<gtk::Editable>().is_some_and(|e| e.is_editable());
    text || entry || focus.ancestor(gtk::Popover::static_type()).is_some()
}

/// Is the focus on another list, such as the folders? There, A or Delete would seem to be about
/// what is selected in it and not about the open message.
fn in_other_list(focus: &gtk::Widget) -> bool {
    let list = focus.ancestor(gtk::ListBox::static_type()).and_downcast::<gtk::ListBox>();
    list.is_some_and(|l| {
        STATE.with(|s| !s.borrow().lists.iter().any(|(w, _)| w.upgrade().as_ref() == Some(&l)))
    })
}

/// Keys of the main window.
pub fn install(window: &adw::ApplicationWindow) {
    watch_held(window);
    // Second key of a shortcut: before anyone else, whatever has the focus.
    let second = gtk::EventControllerKey::new();
    second.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = window.downgrade();
    second.connect_key_pressed(move |c, key, _, mods| {
        let pending = STATE.with(|s| s.borrow().pending.clone());
        if pending.is_empty() {
            return glib::Propagation::Proceed;
        }
        // Shift, Ctrl… on their own: the key is still to come.
        let event = c.current_event().and_then(|e| e.downcast::<gtk::gdk::KeyEvent>().ok());
        if event.is_some_and(|e| e.is_modifier()) {
            return glib::Propagation::Proceed;
        }
        set_pending(Vec::new());
        if weak.upgrade().is_none_or(|w| w.visible_dialog().is_some()) {
            return glib::Propagation::Proceed;
        }
        // Any other key cancels it, without doing what it does on its own.
        pressed(c, key, mods, 1, pending).iter().any(|b| run(b.command));
        glib::Propagation::Stop
    });
    window.add_controller(second);

    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |c, key, _, mods| {
        // An open dialog covers the view.
        let window = weak.upgrade().filter(|w| w.visible_dialog().is_none());
        let Some(window) = window else { return glib::Propagation::Proceed };
        let focus = gtk::prelude::GtkWindowExt::focus(&window);
        let typing = focus.as_ref().is_some_and(typing);
        let elsewhere = focus.as_ref().is_some_and(in_other_list);
        first_key(c, key, mods, |b| match b.scope {
            Scope::Compose => false,
            _ if b.is_accel() => false,
            _ if b.anywhere() => true,
            Scope::Menu | Scope::Window => !typing,
            Scope::Mail | Scope::Feeds => !typing && !elsewhere,
        })
    });
    window.add_controller(keys);
    window.connect_visible_dialog_notify(|_| changed());
}

/// Runs the command of a key pressed in the web view of a message, which GTK does not see.
#[cfg(not(target_os = "linux"))]
pub fn run_key(key: Key, mods: Mods) -> bool {
    let wanted = normalize(key, mods);
    let found: Vec<_> = STATE.with(|s| {
        let all = &s.borrow().keys;
        all.iter()
            .filter(|b| b.scope != Scope::Compose && b.anywhere())
            .filter(|b| b.steps == [wanted])
            .map(|b| b.command)
            .collect()
    });
    found.into_iter().any(run)
}

/// Says that `list` is the one of the messages or news. Its keys go before those of the list
/// itself, which takes Enter.
pub fn on_list(list: &gtk::ListBox, scope: Scope) {
    STATE.with(|s| {
        let lists = &mut s.borrow_mut().lists;
        lists.retain(|(w, _)| w.upgrade().is_some());
        lists.push((list.downgrade(), scope));
    });
    list.connect_map(|_| changed());
    list.connect_unmap(|_| changed());
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |c, key, _, mods| first_key(c, key, mods, |b| b.scope == scope));
    list.add_controller(keys);
}

/// Keys of the composer: before the text, which takes Enter for itself.
pub fn on_compose(dialog: &adw::Dialog, f: impl Fn(Command) -> bool + 'static) {
    let f: Handler = Rc::new(f);
    STATE.with(|s| {
        let list = &mut s.borrow_mut().composers;
        list.retain(|(d, _)| d.upgrade().is_some());
        list.push((dialog.downgrade(), f.clone()));
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |c, key, _, mods| {
        let all = STATE.with(|s| s.borrow().keys.clone());
        let keys = all.into_iter().filter(|b| b.scope == Scope::Compose).collect();
        stop_if(pressed(c, key, mods, 0, keys).iter().any(|b| f(b.command)))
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
            let others: Vec<_> = conflicts(&c, i, i.default).iter().map(|o| o.id).collect();
            assert!(others.is_empty(), "{} uses {}, like {others:?}", i.id, i.default);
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
        let id = |c: &KeyboardConfig, i, a| conflicts(c, get(i), a).first().map(|o| o.id);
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
        let ctrl = PRIMARY;
        assert!(rejection(Scope::Mail, Key::r, Mods::empty()).is_none());
        assert!(rejection(Scope::Window, Key::r, Mods::empty()).is_none());
        assert!(rejection(Scope::Compose, Key::r, Mods::empty()).is_some());
        assert!(rejection(Scope::Compose, Key::r, Mods::SHIFT_MASK).is_some());
        assert!(rejection(Scope::Window, Key::r, ctrl).is_none());
        assert!(rejection(Scope::Window, Key::F9, Mods::empty()).is_none());
        assert!(rejection(Scope::Compose, Key::v, ctrl).is_some());
        assert!(rejection(Scope::Mail, Key::Down, Mods::empty()).is_some());
        assert!(rejection(Scope::Mail, Key::Return, Mods::empty()).is_some());
        assert!(rejection(Scope::Feeds, Key::Return, Mods::empty()).is_none());
    }

    #[test]
    fn two_keys_in_a_row() {
        let plain = |k| (k, Mods::empty());
        let c = KeyboardConfig::default();
        assert!(clash("g i", "g i") && clash("g", "g i") && clash("g i", "g"));
        assert!(!clash("g i", "g d") && !clash("i", "g i") && !clash("", "g i"));
        // On its own, G would leave no way to press the ones that start with it.
        assert_eq!(conflicts(&c, get("mail-star"), "g").len(), 6);
        assert_eq!(conflicts(&c, get("mail-star"), "g s").len(), 0);
        assert!(usable(Scope::Window, &[plain(Key::g), plain(Key::i)]));
        assert!(!usable(Scope::Window, &[plain(Key::g), plain(Key::Escape)]));
        assert!(!usable(Scope::Compose, &[(Key::k, Mods::CONTROL_MASK), plain(Key::i)]));
    }

    #[test]
    fn chosen_keys_win_over_new_defaults() {
        let mut c = KeyboardConfig::default();
        set_accel(&mut c, get("mail-archive"), "g");
        assert_eq!(accel(&c, get("go-inbox")), "");
        assert_eq!(accel(&c, get("mail-archive")), "g");
        // In the news it is another G.
        c.shortcuts.clear();
        set_accel(&mut c, get("news-star"), "n");
        assert_eq!(accel(&c, get("mail-next")), "n");
    }

    #[test]
    fn cmd_is_the_ctrl_of_a_mac() {
        let (ctrl, cmd, shift) = (Mods::CONTROL_MASK, Mods::META_MASK, Mods::SHIFT_MASK);
        assert_eq!(from_settings(ctrl | shift, true), cmd | shift);
        assert_eq!(from_settings(cmd, true), cmd);
        assert_eq!(from_settings(ctrl | shift, false), ctrl | shift);
        for mods in [ctrl, cmd, ctrl | cmd, shift | Mods::ALT_MASK] {
            assert_eq!(from_settings(to_settings(mods, true), true), mods);
        }
    }

    #[test]
    fn caps_lock_and_keypad() {
        assert_eq!(normalize(Key::J, Mods::LOCK_MASK), (Key::j, Mods::empty()));
        assert_eq!(normalize(Key::J, Mods::SHIFT_MASK), (Key::j, Mods::SHIFT_MASK));
        assert_eq!(normalize(Key::KP_3, Mods::empty()), (Key::_3, Mods::empty()));
    }
}
