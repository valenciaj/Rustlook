// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → Keyboard page: every shortcut, to change it, remove it or restore it.

use crate::icons::RowIcon;
use crate::shortcuts::{self, COMMANDS, Info, Scope};
use adw::prelude::*;
use gtk::gdk::Key;
use gtk::glib;
use rustlook_core::config::{Config, KeyboardConfig};
use rustlook_i18n::{tr, trf};
use std::cell::RefCell;
use std::rc::Rc;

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
            r.key.set_accelerator(shortcuts::accel(&c, r.info));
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
        let conflict = shortcuts::conflict(&self.config.borrow(), info, accel);
        let Some(other) = conflict else { return self.set(info, accel) };
        let key = gtk::accelerator_parse(accel)
            .map(|(k, m)| gtk::accelerator_get_label(k, m).to_string())
            .unwrap_or_default();
        let alert = adw::AlertDialog::new(
            Some(&trf!("{key} is already in use", key = key)),
            Some(&trf!(
                "“{other}” uses it. If you replace it, that command is left without a key.",
                other = other.title()
            )),
        );
        alert.add_responses(&[("cancel", tr("Cancel")), ("replace", tr("Replace"))]);
        alert.set_response_appearance("replace", adw::ResponseAppearance::Suggested);
        let (p, accel) = (self.clone(), accel.to_string());
        alert.connect_response(Some("replace"), move |_, _| {
            shortcuts::set_accel(&mut p.config.borrow_mut(), other, "");
            p.set(info, &accel);
        });
        alert.present(Some(parent));
    }
}

/// Adds the page. Changes work right away and are saved when Preferences closes.
pub fn page(dialog: &adw::PreferencesDialog, c: &Config) -> Rc<Prefs> {
    let page = adw::PreferencesPage::builder()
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
            tr("Press a command to change its key."),
            [Scope::Window, Scope::Menu].as_slice(),
        ),
        (
            tr("Mail"),
            tr("Keys without Ctrl or Alt work with the focus on the message list."),
            &[Scope::Mail],
        ),
        (
            tr("News"),
            tr("Keys without Ctrl or Alt work with the focus on the news list."),
            &[Scope::Feeds],
        ),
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

fn row(dialog: &adw::PreferencesDialog, prefs: &Rc<Prefs>, info: &'static Info) -> adw::ActionRow {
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

/// Asks for a key and passes it to `done` (empty: none).
fn record(parent: &impl IsA<gtk::Widget>, info: &Info, done: impl Fn(&str) + 'static) {
    let status = adw::StatusPage::builder()
        .icon_name("input-keyboard-symbolic")
        .title(info.title())
        .description(tr("Press the new key, Backspace to leave it without one or Esc to cancel."))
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
    dialog.connect_closed(|_| shortcuts::set_menu_accels(true));

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (weak, scope) = (dialog.downgrade(), info.scope);
    keys.connect_key_pressed(move |_, key, _, mods| {
        let Some(d) = weak.upgrade() else { return glib::Propagation::Proceed };
        let (key, mods) = shortcuts::normalize(key, mods);
        let accel = match key {
            Key::Escape if mods.is_empty() => {
                d.close();
                return glib::Propagation::Stop;
            }
            Key::BackSpace if mods.is_empty() => String::new(),
            // Ctrl, Shift… on their own: the rest of the combination is still to come.
            _ if !gtk::accelerator_valid(key, mods) => return glib::Propagation::Stop,
            _ => {
                if let Some(why) = shortcuts::rejection(scope, key, mods) {
                    status.set_description(Some(why));
                    return glib::Propagation::Stop;
                }
                gtk::accelerator_name(key, mods).into()
            }
        };
        d.close();
        done(&accel);
        glib::Propagation::Stop
    });
    dialog.add_controller(keys);
    dialog.present(Some(parent));
}
