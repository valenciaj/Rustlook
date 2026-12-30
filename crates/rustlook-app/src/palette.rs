// SPDX-License-Identifier: GPL-3.0-or-later
//! Command palette: type a few letters and press Enter to run any command or go to any folder.
//!
//! Nothing has to be added here for a new command. It offers:
//!
//! - every command of `shortcuts::COMMANDS` that belongs to the view on screen;
//! - the items of every menu made with `icons::menu` whose button is on screen;
//! - what each view adds with [`provide`], such as its folders.

use crate::shortcuts::{self, COMMANDS, Command};
use crate::{icons, mailto};
use adw::prelude::*;
use gtk::gdk::Key;
use gtk::glib;
use rustlook_i18n::{tr, trf};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

/// Rows shown at most: beyond that it is faster to type another letter.
const MAX_ROWS: usize = 60;
/// Commands remembered to show them first.
const MAX_RECENT: usize = 6;

/// Something that can be chosen.
#[derive(Clone)]
pub struct Item {
    icon: String,
    title: String,
    /// Where it belongs: the account of a folder, the view of a command…
    place: String,
    /// Name in the settings, in English: it is also searched.
    id: &'static str,
    /// Shortcut, as in the settings.
    accel: String,
    run: Rc<dyn Fn() -> bool>,
}

impl Item {
    /// `run` returns whether it could do it.
    pub fn new(icon: &str, title: String, place: String, run: impl Fn() -> bool + 'static) -> Self {
        let (icon, accel) = (icon.into(), String::new());
        Self { icon, title, place, id: "", accel, run: Rc::new(run) }
    }

    pub fn with_accel(self, accel: String) -> Self {
        Self { accel, ..self }
    }
}

type Provider = Rc<dyn Fn() -> Vec<Item>>;

thread_local! {
    static PROVIDERS: RefCell<Vec<(glib::WeakRef<gtk::Widget>, Provider)>> = RefCell::default();
    /// Titles of the last ones used, the latest first.
    static RECENT: RefCell<Vec<String>> = RefCell::default();
}

/// Adds what `f` returns each time the palette opens, while `view` exists.
pub fn provide(view: &impl IsA<gtk::Widget>, f: impl Fn() -> Vec<Item> + 'static) {
    PROVIDERS.with_borrow_mut(|p| {
        p.retain(|(w, _)| w.upgrade().is_some());
        p.push((view.upcast_ref::<gtk::Widget>().downgrade(), Rc::new(f)));
    });
}

/// Adds one action that is only offered while `anchor` is on screen: the items of a menu made
/// by hand and the buttons of a view.
pub fn offer(
    anchor: &impl IsA<gtk::Widget>,
    icon: &'static str,
    title: &'static str,
    place: &'static str,
    run: impl Fn() + 'static,
) {
    let run = Rc::new(run);
    let weak = anchor.upcast_ref::<gtk::Widget>().downgrade();
    provide(anchor, move || {
        if !weak.upgrade().is_some_and(|w| w.is_mapped()) {
            return Vec::new();
        }
        let run = run.clone();
        vec![Item::new(icon, title.into(), place.into(), move || {
            run();
            true
        })]
    });
}

fn items() -> Vec<Item> {
    let mut items: Vec<Item> = COMMANDS
        .iter()
        .filter(|i| shortcuts::is_visible(i.scope))
        // Labels have a name of their own in the mail view.
        .filter(|i| !matches!(i.command, Command::Palette | Command::Label(_)))
        .map(|i| {
            let command = i.command;
            let mut item =
                Item::new(i.icon, i.title(), String::new(), move || shortcuts::run(command));
            item.id = i.id;
            item.with_accel(shortcuts::current(command))
        })
        .collect();
    // Many items of the menus are also commands.
    let name = |title: &str| fold(title.trim_end_matches('…'));
    let mut known: HashSet<String> = items.iter().map(|i| name(&i.title)).collect();
    known.insert(name(tr("Command palette")));
    for e in icons::entries() {
        if known.insert(name(&e.label)) {
            let (icon, label) = (e.icon.clone(), e.label.clone());
            items.push(Item::new(&icon, label, String::new(), move || e.activate()));
        }
    }
    let providers = PROVIDERS.with_borrow(|p| p.clone());
    for (view, f) in providers {
        if view.upgrade().is_some() {
            items.extend(f());
        }
    }
    items
}

/// Lower case and without accents.
pub fn fold(text: &str) -> String {
    let apart = glib::normalize(text.to_lowercase(), glib::NormalizeMode::Default);
    apart.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).collect()
}

/// How well `word` matches `text` (both folded): the start of a word, the middle of one, or
/// letters taken from the beginning of several ("gin" for "Go to INbox").
fn word_score(word: &str, text: &str) -> Option<i32> {
    let starts = |i: usize| !text[..i].ends_with(char::is_alphanumeric);
    let found: Vec<usize> = text.match_indices(word).map(|(i, _)| i).collect();
    if found.contains(&0) {
        return Some(100);
    }
    if found.iter().any(|i| starts(*i)) {
        return Some(80);
    }
    if !found.is_empty() {
        return Some(40);
    }
    // Each letter follows the previous one or starts a later word.
    fn spread(word: &[char], text: &[char], from: usize, after: bool) -> bool {
        let Some((first, rest)) = word.split_first() else { return true };
        (from..text.len()).any(|i| {
            let start = i == 0 || !text[i - 1].is_alphanumeric();
            text[i] == *first && (start || (after && i == from)) && spread(rest, text, i + 1, true)
        })
    }
    let (word, text): (Vec<_>, Vec<_>) = (word.chars().collect(), text.chars().collect());
    spread(&word, &text, 0, false).then_some(20)
}

/// How well an item matches what was typed. Every word has to be somewhere.
fn score(query: &str, title: &str, others: &str) -> Option<i32> {
    let (title, others) = (fold(title), fold(others));
    fold(query)
        .split_whitespace()
        .map(|w| word_score(w, &title).or_else(|| word_score(w, &others).map(|s| s / 4)))
        .sum()
}

/// Positions of the items to show, the best first.
fn search(items: &[Item], query: &str, recent: &[String]) -> Vec<usize> {
    let mut found: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(n, i)| {
            let score = score(query, &i.title, &format!("{} {}", i.place, i.id))?;
            let last = recent.iter().position(|r| *r == i.title).unwrap_or(usize::MAX);
            Some((-score, last, n))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, _, n)| n).take(MAX_ROWS).collect()
}

fn remember(title: &str) {
    RECENT.with_borrow_mut(|r| {
        r.retain(|t| t != title);
        r.insert(0, title.into());
        r.truncate(MAX_RECENT);
    });
}

fn row(item: &Item) -> gtk::ListBoxRow {
    let b = icons::content(&item.icon, &item.title);
    if let Some(l) = b.last_child().and_downcast::<gtk::Label>() {
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    }
    if !item.place.is_empty() {
        b.append(
            &gtk::Label::builder()
                .label(&item.place)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["dim-label", "caption"])
                .build(),
        );
    }
    if !item.accel.is_empty() {
        b.append(&gtk::ShortcutLabel::new(&shortcuts::display(&item.accel)));
    }
    gtk::ListBoxRow::builder().child(&b).build()
}

struct Palette {
    items: Vec<Item>,
    /// Which item each row is.
    shown: RefCell<Vec<usize>>,
    entry: gtk::SearchEntry,
    list: gtk::ListBox,
}

impl Palette {
    fn refresh(&self) {
        let query = self.entry.text();
        let found = RECENT.with_borrow(|r| search(&self.items, &query, r));
        self.list.remove_all();
        for n in &found {
            self.list.append(&row(&self.items[*n]));
        }
        self.shown.replace(found);
        self.select(0);
    }

    /// Selects a row and scrolls to it, without taking the focus from the text.
    fn select(&self, at: i32) {
        let Some(row) = self.list.row_at_index(at) else { return };
        self.list.select_row(Some(&row));
        let list = self.list.downgrade();
        // New rows have no place until they are drawn.
        glib::idle_add_local_once(move || {
            let Some(list) = list.upgrade() else { return };
            let (Some(a), Some(r)) = (list.adjustment(), row.compute_bounds(&list)) else { return };
            a.clamp_page(f64::from(r.y()), f64::from(r.y() + r.height()));
        });
    }

    fn step(&self, by: i32) {
        let rows = self.shown.borrow().len() as i32;
        let at = self.list.selected_row().map_or(0, |r| r.index());
        if rows > 0 {
            // Past the end: start again from the other side.
            self.select((at + by).rem_euclid(rows));
        }
    }
}

/// Opens the palette over the window, unless there is already a dialog.
pub fn present(window: &adw::ApplicationWindow) {
    if window.visible_dialog().is_some() {
        return;
    }
    let entry = gtk::SearchEntry::builder()
        .placeholder_text(tr("Type a command or a folder"))
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    list.set_placeholder(Some(
        &gtk::Label::builder()
            .label(tr("No results"))
            .css_classes(["dim-label"])
            .margin_top(24)
            .margin_bottom(24)
            .build(),
    ));
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&entry);
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    content.append(&scrolled);
    let dialog = adw::Dialog::builder()
        .title(tr("Command palette"))
        .content_width(620)
        .content_height(460)
        .child(&content)
        .focus_widget(&entry)
        .build();

    let palette = Rc::new(Palette {
        items: items(),
        shown: RefCell::default(),
        entry: entry.clone(),
        list: list.clone(),
    });
    palette.refresh();

    let p = palette.clone();
    // Not `search-changed`, which waits: Enter would run the previous result.
    entry.connect_changed(move |_| p.refresh());
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let p = Rc::downgrade(&palette);
    keys.connect_key_pressed(move |_, key, _, _| {
        let Some(p) = p.upgrade() else { return glib::Propagation::Proceed };
        match key {
            Key::Down | Key::KP_Down => p.step(1),
            Key::Up | Key::KP_Up => p.step(-1),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    entry.add_controller(keys);

    // Run once it is closed: until then, the dialog has the focus and covers the view.
    let chosen: Rc<Cell<Option<usize>>> = Rc::default();
    let (c, d) = (chosen.clone(), dialog.downgrade());
    let p = Rc::downgrade(&palette);
    let choose = move |row: Option<gtk::ListBoxRow>| {
        let (Some(p), Some(d), Some(row)) = (p.upgrade(), d.upgrade(), row) else { return };
        c.set(p.shown.borrow().get(row.index() as usize).copied());
        d.close();
    };
    let (f, l) = (choose.clone(), list.downgrade());
    entry.connect_activate(move |_| f(l.upgrade().and_then(|l| l.selected_row())));
    list.connect_row_activated(move |_, row| choose(Some(row.clone())));
    let d = dialog.downgrade();
    entry.connect_stop_search(move |_| {
        if let Some(d) = d.upgrade() {
            d.close();
        }
    });
    dialog.connect_closed(move |_| {
        let Some(item) = chosen.take().map(|n| palette.items[n].clone()) else { return };
        glib::idle_add_local_once(move || {
            remember(&item.title);
            if !(item.run)() {
                mailto::toast(&trf!("“{name}” cannot be used right now", name = item.title));
            }
        });
    });
    dialog.present(Some(window));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(titles: &[&str], query: &str, recent: &[&str]) -> Vec<String> {
        let items: Vec<_> =
            titles.iter().map(|t| Item::new("", t.to_string(), String::new(), || true)).collect();
        let recent: Vec<_> = recent.iter().map(|r| r.to_string()).collect();
        search(&items, query, &recent).into_iter().map(|n| items[n].title.clone()).collect()
    }

    #[test]
    fn finds_by_pieces_and_without_accents() {
        let all = ["Ir a Calendario", "Añadir cuenta", "Posición", "Go to Inbox"];
        assert_eq!(find(&all, "anadir", &[]), ["Añadir cuenta"]);
        assert_eq!(find(&all, "POSICION", &[]), ["Posición"]);
        assert_eq!(find(&all, "gin", &[]), ["Go to Inbox"]);
        assert_eq!(find(&all, "cal ir", &[]), ["Ir a Calendario"]);
        assert!(find(&all, "gx", &[]).is_empty());
        // Loose letters from the middle of words are not a match.
        assert!(find(&all, "nox", &[]).is_empty());
    }

    #[test]
    fn the_best_and_the_latest_first() {
        let all = ["Unarchive", "Go to Archive", "Archive message", "Reply"];
        let best = ["Archive message", "Go to Archive", "Unarchive"];
        assert_eq!(find(&all, "archive", &["Unarchive"]), best);
        assert_eq!(find(&all, "", &["Reply"])[0], "Reply");
        assert_eq!(find(&all, "", &[]).len(), 4);
    }
}
