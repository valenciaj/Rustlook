// SPDX-License-Identifier: GPL-3.0-or-later
//! Spelling checker of the composer: underlines misspelled words. Their context menu has the
//! corrections; that of the rest of the text gets a submenu with the settings.
//!
//! The marks are a tag in the buffer, [`TAG`], that is not part of the message.

use crate::{icons, run_bg};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use rustlook_core::config::SpellingConfig;
use rustlook_i18n::{tr, trf};
use rustlook_service::{Service, config};
use rustlook_spell::{Available, Dictionary, Speller};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

/// Name of the tag that underlines misspelled words.
const TAG: &str = "spelling-error";
/// Pause in typing after which the text is checked.
const DELAY: Duration = Duration::from_millis(300);
const MAX_SUGGESTIONS: usize = 6;

/// Dictionaries already read: they are kept for the next message.
static LOADED: LazyLock<Mutex<HashMap<String, Arc<Dictionary>>>> = LazyLock::new(Mutex::default);

thread_local! {
    /// Words ignored until Rustlook closes.
    static IGNORED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Dictionaries installed on this computer or shipped with Rustlook.
pub fn available() -> Vec<Available> {
    rustlook_spell::find(&data_dirs())
}

fn data_dirs() -> Vec<PathBuf> {
    std::iter::once(glib::user_data_dir()).chain(glib::system_data_dirs()).collect()
}

/// Languages of the system, in order of preference.
fn locales() -> Vec<String> {
    glib::language_names()
        .iter()
        .map(|l| l.to_string())
        // macOS and Windows may not give a locale to GLib.
        .chain([rustlook_i18n::language().to_string()])
        .collect()
}

/// Lets the REST API check the spelling with the same dictionaries.
pub fn share_sources(service: &Service) {
    service.set_spelling_sources(data_dirs(), locales());
}

/// Codes of the dictionaries in use with the setting `chosen`.
pub fn languages(available: &[Available], chosen: &[String]) -> Vec<String> {
    rustlook_spell::pick(available, chosen, &locales())
}

/// Checks the spelling of what is written in `view`.
pub fn attach(view: &gtk::TextView, service: &Arc<Service>) {
    let buffer = view.buffer();
    if buffer.tag_table().lookup(TAG).is_none() {
        let tag = gtk::TextTag::builder().name(TAG).underline(gtk::pango::Underline::Error).build();
        buffer.tag_table().add(&tag);
    }
    let checker = Rc::new(Checker {
        view: view.downgrade(),
        service: service.clone(),
        speller: RefCell::default(),
        load: Cell::new(0),
        timer: RefCell::new(None),
        typed_at: Cell::new(-1),
        held: Cell::new(false),
        word: RefCell::new(None),
        available: available(),
    });
    let extra = gio::Menu::new();
    extra.append_submenu(Some(tr("Spelling")), &checker.settings_menu());
    view.set_extra_menu(Some(&extra));
    checker.add_actions(view);
    {
        let c = checker.clone();
        buffer.connect_changed(move |b| {
            c.typed_at.set(b.cursor_position());
            c.schedule();
        });
        let c = checker.clone();
        buffer.connect_cursor_position_notify(move |b| {
            // The word being typed was left for later: the cursor has now left it.
            if c.held.get() && b.cursor_position() != c.typed_at.get() {
                c.schedule();
            }
        });
    }
    {
        // Before the text view, which would open its own menu.
        let click = gtk::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let c = checker.clone();
        click.connect_pressed(move |g, _, x, y| {
            let opened = g.current_event().is_some_and(|e| e.triggers_context_menu())
                && c.view.upgrade().is_some_and(|view| {
                    let window = gtk::TextWindowType::Widget;
                    let (x, y) = view.window_to_buffer_coords(window, x as i32, y as i32);
                    view.iter_at_location(x, y).is_some_and(|at| c.open_menu(&view, at))
                });
            g.set_state(if opened {
                gtk::EventSequenceState::Claimed
            } else {
                gtk::EventSequenceState::Denied
            });
        });
        view.add_controller(click);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let c = checker.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            let opened = (key == gdk::Key::Menu || (key == gdk::Key::F10 && shift))
                && c.view.upgrade().is_some_and(|view| {
                    let buffer = view.buffer();
                    c.open_menu(&view, buffer.iter_at_mark(&buffer.get_insert()))
                });
            if opened { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        view.add_controller(keys);
    }
    checker.reload();
}

/// The word the context menu is about.
struct Target {
    start: gtk::TextMark,
    end: gtk::TextMark,
    text: String,
    /// Where the menu opens, in the coordinates of the view.
    place: gdk::Rectangle,
}

struct Checker {
    view: glib::WeakRef<gtk::TextView>,
    service: Arc<Service>,
    speller: RefCell<Speller>,
    /// Number of the last load of dictionaries: an earlier one that ends later is discarded.
    load: Cell<u32>,
    timer: RefCell<Option<glib::SourceId>>,
    /// Where the last change left the cursor.
    typed_at: Cell<i32>,
    /// The word at the cursor is wrong but not marked, because it is still being typed.
    held: Cell<bool>,
    word: RefCell<Option<Target>>,
    available: Vec<Available>,
}

impl Checker {
    fn schedule(self: &Rc<Self>) {
        if let Some(t) = self.timer.take() {
            t.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(DELAY, move || {
            if let Some(c) = weak.upgrade() {
                c.timer.replace(None);
                c.check();
            }
        });
        self.timer.replace(Some(id));
    }

    /// Reads the dictionaries of the current settings, if needed, and checks the text.
    fn reload(self: &Rc<Self>) {
        let load = self.load.get() + 1;
        self.load.set(load);
        let settings = self.service.settings().spelling;
        let codes = if settings.enabled {
            languages(&self.available, &settings.languages)
        } else {
            Vec::new()
        };
        let wanted: Vec<Available> =
            self.available.iter().filter(|a| codes.contains(&a.code)).cloned().collect();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let dictionaries = run_bg(async move {
                tokio::task::spawn_blocking(move || wanted.iter().filter_map(read).collect())
                    .await
                    .unwrap_or_default()
            })
            .await;
            let Some(c) = weak.upgrade().filter(|c| c.load.get() == load) else { return };
            let ignored = IGNORED.with_borrow(Vec::clone);
            c.speller
                .replace(Speller::new(dictionaries, settings.words.into_iter().chain(ignored)));
            c.check();
        });
    }

    /// Marks the misspelled words, touching only the marks that change.
    fn check(&self) {
        let Some(view) = self.view.upgrade() else { return };
        let buffer = view.buffer();
        let Some(tag) = buffer.tag_table().lookup(TAG) else { return };
        // `slice`, unlike `text`, has a character for each embedded object: offsets match.
        let text = buffer.slice(&buffer.start_iter(), &buffer.end_iter(), true);
        let mut wrong: Vec<(i32, i32)> = self
            .speller
            .borrow_mut()
            .errors(&text)
            .iter()
            .map(|w| (w.start as i32, w.end as i32))
            .collect();
        let cursor = buffer.cursor_position();
        let before = wrong.len();
        if cursor == self.typed_at.get() {
            wrong.retain(|w| w.1 != cursor);
        }
        self.held.set(wrong.len() != before);

        let marked = marked(&buffer, &tag);
        let range = |w: &(i32, i32)| (buffer.iter_at_offset(w.0), buffer.iter_at_offset(w.1));
        for w in marked.iter().filter(|w| wrong.binary_search(w).is_err()) {
            let (a, b) = range(w);
            buffer.remove_tag(&tag, &a, &b);
        }
        for w in wrong.iter().filter(|w| marked.binary_search(w).is_err()) {
            let (a, b) = range(w);
            buffer.apply_tag(&tag, &a, &b);
        }
    }

    /// Opens the menu of the word at `at`. Returns `false` if it is not marked.
    fn open_menu(self: &Rc<Self>, view: &gtk::TextView, at: gtk::TextIter) -> bool {
        self.forget_word();
        let buffer = view.buffer();
        let Some((start, end)) = marked_word(&buffer, at) else { return false };
        let text = buffer.text(&start, &end, false).to_string();
        let (popover, list) = icons::empty_menu();
        let add = |icon: &str, label: &str, f: fn(&Rc<Self>, &str)| {
            let (c, value) = (Rc::downgrade(self), label.to_string());
            let item = icons::menu_item(&popover, &icons::content(icon, label), move |_| {
                if let Some(c) = c.upgrade() {
                    f(&c, &value);
                }
            });
            list.append(&item);
        };
        let fixes = self.speller.borrow().suggest(&text, MAX_SUGGESTIONS);
        for fix in &fixes {
            add("tools-check-spelling-symbolic", fix, |c, fix| c.replace(fix));
        }
        if fixes.is_empty() {
            list.append(
                &gtk::Label::builder()
                    .label(tr("No suggestions"))
                    .css_classes(["dim-label"])
                    .margin_top(6)
                    .margin_bottom(6)
                    .build(),
            );
        }
        list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let own = trf!("Add “{word}” to the dictionary", word = text);
        add("list-add-symbolic", &own, |c, _| c.add_word());
        add("view-conceal-symbolic", tr("Ignore this word"), |c, _| c.ignore_word());
        add("preferences-desktop-locale-symbolic", tr("Languages"), |c, _| c.open_settings());

        let place = view.iter_location(&start).union(&view.iter_location(&end));
        let (x, y) =
            view.buffer_to_window_coords(gtk::TextWindowType::Widget, place.x(), place.y());
        let place = gdk::Rectangle::new(x, y, 1, place.height());
        self.word.replace(Some(Target {
            start: buffer.create_mark(None, &start, true),
            end: buffer.create_mark(None, &end, false),
            text,
            place,
        }));
        popup(&popover, view, &place);
        true
    }

    /// On or off, and languages.
    fn settings_menu(&self) -> gio::Menu {
        let list = gio::Menu::new();
        list.append(Some(tr("Check spelling")), Some("spelling.enabled"));
        for a in &self.available {
            let name = rustlook_spell::language_name(&a.code, &self.available);
            list.append(Some(&name), Some(&format!("spelling.language-{}", a.code)));
        }
        if self.available.is_empty() {
            list.append(Some(tr("No dictionaries installed")), Some("spelling.none"));
        }
        list
    }

    /// Opens the settings where the menu of the word was.
    fn open_settings(&self) {
        let (Some(view), Some(place)) =
            (self.view.upgrade(), self.word.borrow().as_ref().map(|w| w.place))
        else {
            return;
        };
        let menu = gtk::PopoverMenu::from_model(Some(&self.settings_menu()));
        popup(menu.upcast_ref(), &view, &place);
    }

    fn add_word(&self) {
        let Some((_, _, word)) = self.forget_word() else { return };
        self.speller.borrow_mut().accept(&word);
        change(&self.service, |s| {
            if !s.words.contains(&word) {
                s.words.push(word.clone());
            }
        });
        self.check();
    }

    fn ignore_word(&self) {
        let Some((_, _, word)) = self.forget_word() else { return };
        self.speller.borrow_mut().accept(&word);
        IGNORED.with_borrow_mut(|l| l.push(word));
        self.check();
    }

    fn forget_word(&self) -> Option<(gtk::TextIter, gtk::TextIter, String)> {
        let target = self.word.take()?;
        let buffer = self.view.upgrade()?.buffer();
        let range = (buffer.iter_at_mark(&target.start), buffer.iter_at_mark(&target.end));
        buffer.delete_mark(&target.start);
        buffer.delete_mark(&target.end);
        Some((range.0, range.1, target.text))
    }

    fn add_actions(self: &Rc<Self>, view: &gtk::TextView) {
        let group = gio::SimpleActionGroup::new();
        let settings = self.service.settings().spelling;
        let enabled =
            gio::SimpleAction::new_stateful("enabled", None, &settings.enabled.to_variant());
        let weak = Rc::downgrade(self);
        enabled.connect_change_state(move |action, value| {
            let (Some(c), Some(on)) = (weak.upgrade(), value.and_then(|v| v.get::<bool>())) else {
                return;
            };
            action.set_state(&on.to_variant());
            change(&c.service, |s| s.enabled = on);
            c.reload();
        });
        group.add_action(&enabled);
        let in_use = languages(&self.available, &settings.languages);
        for a in &self.available {
            let action = gio::SimpleAction::new_stateful(
                &format!("language-{}", a.code),
                None,
                &in_use.contains(&a.code).to_variant(),
            );
            let (weak, code) = (Rc::downgrade(self), a.code.clone());
            action.connect_change_state(move |action, value| {
                let (Some(c), Some(on)) = (weak.upgrade(), value.and_then(|v| v.get::<bool>()))
                else {
                    return;
                };
                let mut list = languages(&c.available, &c.service.settings().spelling.languages);
                list.retain(|l| *l != code);
                if on {
                    list.push(code.clone());
                }
                // None would mean "the system's language": to check nothing there is the switch.
                if list.is_empty() {
                    return;
                }
                action.set_state(&on.to_variant());
                change(&c.service, |s| s.languages = list.clone());
                c.reload();
            });
            group.add_action(&action);
        }
        view.insert_action_group("spelling", Some(&group));
    }

    /// Writes `fix` in place of the word, with the same format, as a single undo step.
    fn replace(&self, fix: &str) {
        let Some((mut start, mut end, _)) = self.forget_word() else { return };
        let buffer = start.buffer();
        let tags: Vec<gtk::TextTag> =
            start.tags().into_iter().filter(|t| t.name().is_none_or(|n| n != TAG)).collect();
        let offset = start.offset();
        buffer.begin_user_action();
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, fix);
        // After inserting: the editor gives new text the format chosen for typing.
        let (start, end) = (buffer.iter_at_offset(offset), start);
        buffer.remove_all_tags(&start, &end);
        for t in &tags {
            buffer.apply_tag(t, &start, &end);
        }
        buffer.end_user_action();
    }
}

/// Opens a menu below a place of `view`, and removes it when it closes.
fn popup(popover: &gtk::Popover, view: &gtk::TextView, place: &gdk::Rectangle) {
    popover.set_has_arrow(false);
    popover.set_halign(gtk::Align::Start);
    popover.set_position(gtk::PositionType::Bottom);
    popover.set_pointing_to(Some(place));
    popover.set_parent(view);
    popover.connect_closed(|p| {
        // Later: the chosen item's action runs after closing, and needs the parent.
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    popover.popup();
}

fn read(a: &Available) -> Option<Arc<Dictionary>> {
    if let Some(d) = LOADED.lock().unwrap().get(&a.code) {
        return Some(d.clone());
    }
    match rustlook_spell::load(a) {
        Ok(d) => {
            let d = Arc::new(d);
            LOADED.lock().unwrap().insert(a.code.clone(), d.clone());
            Some(d)
        }
        Err(e) => {
            tracing::warn!(error = %e, "could not read the dictionary");
            None
        }
    }
}

/// The marked word at `at`, or that ends there.
fn marked_word(
    buffer: &gtk::TextBuffer,
    at: gtk::TextIter,
) -> Option<(gtk::TextIter, gtk::TextIter)> {
    let tag = buffer.tag_table().lookup(TAG)?;
    if !at.has_tag(&tag) && !at.ends_tag(Some(&tag)) {
        return None;
    }
    let (mut start, mut end) = (at, at);
    if !start.starts_tag(Some(&tag)) {
        start.backward_to_tag_toggle(Some(&tag));
    }
    if !end.ends_tag(Some(&tag)) {
        end.forward_to_tag_toggle(Some(&tag));
    }
    Some((start, end))
}

/// Ranges with the tag, in order.
fn marked(buffer: &gtk::TextBuffer, tag: &gtk::TextTag) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    let mut at = buffer.start_iter();
    loop {
        if !at.starts_tag(Some(tag)) && !at.forward_to_tag_toggle(Some(tag)) {
            return out;
        }
        if !at.starts_tag(Some(tag)) {
            return out;
        }
        let start = at.offset();
        at.forward_to_tag_toggle(Some(tag));
        out.push((start, at.offset()));
    }
}

/// Changes the settings now and in `config.toml`.
fn change(service: &Service, f: impl Fn(&mut SpellingConfig)) {
    let mut current = service.settings();
    f(&mut current.spelling);
    service.set_settings(&current);
    let saved = config::default_config_path().and_then(|path| {
        let mut c = config::load(&path)?;
        f(&mut c.spelling);
        config::save(&path, &c)
    });
    if let Err(e) = saved {
        tracing::warn!(error = %e, "could not save the spelling settings");
    }
}
