// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → Keyboard page: every shortcut, to change it, remove it or restore it.

use crate::icons::RowIcon;
use crate::prefs_dialog::PrefsDialog;
use crate::shortcuts::{self, COMMANDS, Info, Scope, Step};
use adw::prelude::*;
use gtk::gdk::Key;
use gtk::glib;
use rustlook_core::config::{Config, KeyboardConfig};
use rustlook_i18n::{tr, trf};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// To open Preferences on this page.
pub const PAGE_NAME: &str = "keyboard";

/// How long a second key is waited for before taking the first one as the whole shortcut.
const WAIT: Duration = Duration::from_millis(1200);

struct Row {
    info: &'static Info,
    key: gtk::ShortcutLabel,
    reset: gtk::Button,
}

pub struct Prefs {
    config: RefCell<KeyboardConfig>,
    rows: RefCell<Vec<Row>>,
    reset_all: gtk::Button,
}

impl Prefs {
    pub fn apply(&self, c: &mut Config) {
        c.keyboard = self.config.borrow().clone();
    }

    /// Shows the current keys and uses them right away.
    fn refresh(&self) {
        let c = self.config.borrow();
        shortcuts::apply(&c);
        for r in self.rows.borrow().iter() {
            r.key.set_accelerator(&shortcuts::display(shortcuts::accel(&c, r.info)));
            r.reset.set_visible(c.shortcuts.contains_key(r.info.id));
        }
        self.reset_all.set_sensitive(!c.shortcuts.is_empty());
    }

    fn set(&self, info: &Info, accel: &str) {
        shortcuts::set_accel(&mut self.config.borrow_mut(), info, accel);
        self.refresh();
    }

    /// Changes a key; if another command has it, asks before taking it away.
    fn assign(self: &Rc<Self>, parent: &impl IsA<gtk::Widget>, info: &'static Info, accel: &str) {
        let others = shortcuts::conflicts(&self.config.borrow(), info, accel);
        let body = match others.as_slice() {
            [] => return self.set(info, accel),
            [other] => trf!(
                "“{other}” uses it. If you replace it, that command is left without a key.",
                other = other.title()
            ),
            _ => trf!(
                "These use it, or start with it: {others}. If you replace it, they are left \
                 without a key.",
                others = others.iter().map(|o| o.title()).collect::<Vec<_>>().join(", ")
            ),
        };
        let key = shortcuts::readable(accel);
        let alert =
            adw::AlertDialog::new(Some(&trf!("{key} is already in use", key = key)), Some(&body));
        alert.add_responses(&[("cancel", tr("Cancel")), ("replace", tr("Replace"))]);
        alert.set_response_appearance("replace", adw::ResponseAppearance::Suggested);
        let (p, accel) = (self.clone(), accel.to_string());
        alert.connect_response(Some("replace"), move |_, _| {
            for other in &others {
                shortcuts::set_accel(&mut p.config.borrow_mut(), other, "");
            }
            p.set(info, &accel);
        });
        alert.present(Some(parent));
    }
}

/// Adds the page. Changes work right away and are saved when Preferences closes.
pub fn page(dialog: &PrefsDialog, c: &Config) -> Rc<Prefs> {
    let page = adw::PreferencesPage::builder()
        .name(PAGE_NAME)
        .title(tr("Keyboard"))
        .icon_name("input-keyboard-symbolic")
        .build();
    dialog.add(&page);
    let reset_all = gtk::Button::builder()
        .label(tr("Restore all"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let prefs = Rc::new(Prefs {
        config: RefCell::new(c.keyboard.clone()),
        rows: RefCell::default(),
        reset_all: reset_all.clone(),
    });

    let groups = [
        (
            tr("General"),
            tr("Press a command to change its key, or two keys in a row, such as G and then I. \
                 Keys without Ctrl or Alt do not work while typing."),
            [Scope::Window, Scope::Menu].as_slice(),
        ),
        (tr("Mail"), "", &[Scope::Mail]),
        (tr("News"), "", &[Scope::Feeds]),
        (tr("Composing"), "", &[Scope::Compose]),
    ];
    for (n, (title, description, scopes)) in groups.into_iter().enumerate() {
        let group = adw::PreferencesGroup::builder().title(title).description(description).build();
        if n == 0 {
            group.set_header_suffix(Some(&reset_all));
        }
        for info in COMMANDS.iter().filter(|i| scopes.contains(&i.scope)) {
            group.add(&row(dialog, &prefs, info));
        }
        page.add(&group);
    }

    let (p, d) = (prefs.clone(), dialog.clone());
    reset_all.connect_clicked(move |_| {
        let alert = adw::AlertDialog::new(
            Some(tr("Restore all shortcuts?")),
            Some(tr("Your changes to the keyboard will be lost.")),
        );
        alert.add_responses(&[("cancel", tr("Cancel")), ("reset", tr("Restore"))]);
        alert.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
        let p = p.clone();
        alert.connect_response(Some("reset"), move |_, _| {
            p.config.borrow_mut().shortcuts.clear();
            p.refresh();
        });
        alert.present(Some(&d));
    });
    prefs.refresh();
    prefs
}

fn row(dialog: &PrefsDialog, prefs: &Rc<Prefs>, info: &'static Info) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(info.title())
        .activatable(true)
        .build()
        .with_icon(info.icon);
    let key = gtk::ShortcutLabel::builder()
        .disabled_text(tr("No shortcut"))
        .valign(gtk::Align::Center)
        .build();
    let reset = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text(tr("Restore the default key"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    row.add_suffix(&key);
    row.add_suffix(&reset);
    {
        let (p, d) = (prefs.clone(), dialog.clone());
        reset.connect_clicked(move |_| p.assign(&d, info, info.default));
    }
    let (p, d) = (prefs.clone(), dialog.clone());
    row.connect_activated(move |_| {
        let (p, d2) = (p.clone(), d.clone());
        record(&d, info, move |accel| p.assign(&d2, info, accel));
    });
    prefs.rows.borrow_mut().push(Row { info, key, reset });
    row
}

/// Asks for a shortcut and passes it to `done` (empty: none).
fn record(parent: &impl IsA<gtk::Widget>, info: &Info, done: impl Fn(&str) + 'static) {
    let single = info.scope == Scope::Compose;
    let status = adw::StatusPage::builder()
        .icon_name("input-keyboard-symbolic")
        .title(info.title())
        .description(if single {
            tr("Press the new key, Backspace to leave it without one or Esc to cancel.")
        } else {
            tr("Press the new key, or two in a row. Backspace leaves it without one and Esc \
                cancels.")
        })
        .focusable(true)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&status));
    let dialog = adw::Dialog::builder()
        .title(tr("New shortcut"))
        .content_width(420)
        .child(&view)
        .focus_widget(&status)
        .build();
    // Otherwise, the main menu's keys would open their window instead of being read.
    shortcuts::set_menu_accels(false);

    // First key, while the second one is waited for.
    let first: Rc<Cell<Option<Step>>> = Rc::default();
    let timeout: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    {
        let (first, timeout) = (first.clone(), timeout.clone());
        dialog.connect_closed(move |_| {
            first.set(None);
            if let Some(t) = timeout.take() {
                t.remove();
            }
            shortcuts::set_menu_accels(true);
        });
    }
    let weak = dialog.downgrade();
    let finish = Rc::new(move |steps: &[Step]| {
        if let Some(d) = weak.upgrade() {
            d.close();
            done(&shortcuts::write(steps));
        }
    });

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (weak, scope) = (dialog.downgrade(), info.scope);
    keys.connect_key_pressed(move |_, key, _, mods| {
        let Some(d) = weak.upgrade() else { return glib::Propagation::Proceed };
        let step @ (key, mods) = shortcuts::normalize(key, mods);
        match key {
            Key::Escape if mods.is_empty() => {
                d.close();
                return glib::Propagation::Stop;
            }
            Key::BackSpace if mods.is_empty() => {
                finish(&[]);
                return glib::Propagation::Stop;
            }
            // Ctrl, Shift… on their own: the rest of the combination is still to come.
            _ if !gtk::accelerator_valid(key, mods) => return glib::Propagation::Stop,
            _ => {}
        }
        if let Some(why) = shortcuts::rejection(scope, key, mods) {
            status.set_description(Some(why));
            return glib::Propagation::Stop;
        }
        if let Some(first) = first.get() {
            finish(&[first, step]);
        } else if single {
            finish(&[step]);
        } else {
            first.set(Some(step));
            status.set_description(Some(&trf!(
                "{key}… and another key, or wait to use it on its own.",
                key = gtk::accelerator_get_label(key, mods)
            )));
            let (f, t) = (finish.clone(), timeout.clone());
            let id = glib::timeout_add_local_once(WAIT, move || {
                // It has already run: it must not be removed.
                t.take();
                f(&[step]);
            });
            timeout.replace(Some(id));
        }
        glib::Propagation::Stop
    });
    dialog.add_controller(keys);
    dialog.present(Some(parent));
}
