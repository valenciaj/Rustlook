// SPDX-License-Identifier: GPL-3.0-or-later
//! Frame of the Preferences window: a column with the pages by topic, and a search over every
//! setting.
//!
//! A new page only has to be added with [`PrefsDialog::add`], with a name, and that name put in
//! [`SECTIONS`]. Its rows are found by the search without doing anything else.

use crate::icons;
use crate::palette::fold;
use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::gdk::{Key, ModifierType};
use gtk::glib;
use rustlook_i18n::{msg, tr};
use std::cell::{Cell, RefCell};

/// Pages of the column by their name, in order. One that is missing here goes at the end.
const SECTIONS: &[(&str, &[&str])] = &[
    (msg!("Application"), &["general", "appearance", "notifications", "keyboard"]),
    (
        msg!("Mail"),
        &[
            "reading",
            "composing",
            "sending",
            "labels",
            "junk",
            "archive",
            "encryption",
            "translation",
        ],
    ),
    (msg!("Organiser"), &["calendar", "tasks", "notes", "news"]),
    (msg!("Your data"), &["devices", "storage", "backups", "import"]),
    (msg!("Advanced"), &["cloud", "api"]),
];

thread_local! {
    /// The one that is open.
    static OPEN: glib::WeakRef<PrefsDialog> = glib::WeakRef::new();
    /// Size it was left with, and whether it was maximised, until Rustlook ends.
    static SIZE: Cell<(i32, i32, bool)> = const { Cell::new((920, 680, false)) };
}

/// Results shown at most.
const MAX_RESULTS: usize = 40;
/// How long a setting stays highlighted after choosing it in the search.
const HIGHLIGHT: std::time::Duration = std::time::Duration::from_millis(1600);

/// Position of a page: its section and its place in it.
fn place(name: &str) -> (usize, usize) {
    let found = SECTIONS
        .iter()
        .enumerate()
        .find_map(|(s, (_, pages))| Some((s, pages.iter().position(|p| *p == name)?)));
    found.unwrap_or((SECTIONS.len() - 1, usize::MAX))
}

/// Something the search can find.
struct Entry {
    title: String,
    /// Page and group it is in.
    path: String,
    icon: Option<glib::GString>,
    page: String,
    target: gtk::Widget,
    /// Title and the rest of the text, already folded.
    text: (String, String),
}

/// How well the words match (more is better), or `None` if one of them is nowhere.
fn score(words: &[&str], title: &str, others: &str) -> Option<u32> {
    let starts = |text: &str, word: &str| {
        text.match_indices(word).any(|(i, _)| !text[..i].ends_with(char::is_alphanumeric))
    };
    words
        .iter()
        .map(|w| match () {
            _ if title.starts_with(w) => Some(8),
            _ if starts(title, w) => Some(6),
            _ if title.contains(w) => Some(3),
            _ if starts(others, w) => Some(1),
            _ => None,
        })
        .sum()
}

/// Text without its Pango markup, if it has any.
fn plain(text: &str, markup: bool) -> String {
    match gtk::pango::parse_markup(text, '\0') {
        Ok((_, plain, _)) if markup => plain.into(),
        _ => text.into(),
    }
}

/// Every setting under `widget`, whatever is not hidden.
fn collect(widget: &gtk::Widget, page: &(String, String), group: &str, into: &mut Vec<Entry>) {
    if !widget.get_visible() {
        return;
    }
    let mut group = group.to_string();
    let mut add = |title: String, path: String, others: String| {
        let icon = widget.is::<adw::PreferencesRow>().then(|| row_icon(widget)).flatten();
        let text = (fold(&title), fold(&format!("{others} {path}")));
        let (page, target) = (page.0.clone(), widget.clone());
        into.push(Entry { title, path, icon, page, target, text });
    };
    if let Some(g) = widget.downcast_ref::<adw::PreferencesGroup>() {
        group = plain(&g.title(), true);
        if !group.is_empty() && group != page.1 {
            let about = plain(&g.description().unwrap_or_default(), true);
            add(group.clone(), page.1.clone(), about);
        }
    } else if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>() {
        let title = plain(&row.title(), row.uses_markup());
        if !title.is_empty() {
            let path = match group.as_str() {
                "" => page.1.clone(),
                g if g == page.1 => page.1.clone(),
                g => format!("{} › {g}", page.1),
            };
            add(title, path, row_details(row));
        }
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        collect(&c, page, &group, into);
        child = c.next_sibling();
    }
}

/// Subtitle of a row, and the options of the ones that have a list.
fn row_details(row: &adw::PreferencesRow) -> String {
    let mut text = String::new();
    if let Some(r) = row.downcast_ref::<adw::ActionRow>() {
        text.push_str(&r.subtitle().unwrap_or_default());
    } else if let Some(r) = row.downcast_ref::<adw::ExpanderRow>() {
        text.push_str(&r.subtitle());
    }
    if let Some(options) = row.downcast_ref::<adw::ComboRow>().and_then(|r| r.model()) {
        for o in options.iter::<glib::Object>().flatten() {
            if let Some(o) = o.downcast_ref::<gtk::StringObject>() {
                text.push(' ');
                text.push_str(&o.string());
            }
        }
    }
    text
}

/// Icon a row starts with (see `icons::RowIcon`).
fn row_icon(widget: &gtk::Widget) -> Option<glib::GString> {
    if let Some(name) = widget.downcast_ref::<gtk::Image>().and_then(|i| i.icon_name()) {
        return Some(name);
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        if let Some(name) = row_icon(&c) {
            return Some(name);
        }
        child = c.next_sibling();
    }
    None
}

fn sidebar_row(icon: &str, title: &str, path: Option<&str>) -> gtk::ListBoxRow {
    let content = icons::content(icon, title);
    if let Some(label) = content.last_child().and_downcast::<gtk::Label>() {
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        if let Some(path) = path {
            label.set_ellipsize(gtk::pango::EllipsizeMode::None);
            label.set_wrap(true);
            content.remove(&label);
            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            text.append(&label);
            text.append(
                &gtk::Label::builder()
                    .label(path)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
            text.set_margin_top(6);
            text.set_margin_bottom(6);
            content.append(&text);
        }
    }
    gtk::ListBoxRow::builder().child(&content).build()
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PrefsDialog {
        pub toasts: adw::ToastOverlay,
        pub split: adw::NavigationSplitView,
        pub content: adw::NavigationPage,
        pub stack: gtk::Stack,
        /// The pages, what the search has found, or that there is nothing.
        pub side: gtk::Stack,
        pub search: gtk::SearchEntry,
        pub list: gtk::ListBox,
        pub results: gtk::ListBox,
        /// Pages in the order of the column.
        pub pages: RefCell<Vec<adw::PreferencesPage>>,
        pub(super) found: RefCell<Vec<Entry>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PrefsDialog {
        const NAME: &'static str = "RustlookPrefsDialog";
        type Type = super::PrefsDialog;
        type ParentType = adw::Window;
    }

    impl ObjectImpl for PrefsDialog {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build();
        }
    }
    impl WidgetImpl for PrefsDialog {}
    impl WindowImpl for PrefsDialog {}
    impl AdwWindowImpl for PrefsDialog {}
}

glib::wrapper! {
    pub struct PrefsDialog(ObjectSubclass<imp::PrefsDialog>)
        @extends adw::Window, gtk::Window, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native, gtk::Root,
            gtk::ShortcutManager;
}

impl PrefsDialog {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn build(&self) {
        thread_local! {
            static CSS: std::cell::OnceCell<()> = const { std::cell::OnceCell::new() };
        }
        CSS.with(|c| _ = c.get_or_init(load_css));
        let w = self.imp();
        self.set_title(Some(tr("Preferences")));
        let (width, height, maximized) = SIZE.get();
        self.set_default_size(width, height);
        self.set_maximized(maximized);
        // The smallest it can get: without it, the breakpoint is not allowed.
        self.set_size_request(360, 300);

        w.search.set_placeholder_text(Some(tr("Search settings")));
        w.search.set_margin_start(12);
        w.search.set_margin_end(12);
        w.search.set_margin_bottom(6);
        for (list, name) in [(&w.list, "pages"), (&w.results, "results")] {
            list.add_css_class("navigation-sidebar");
            let scrolled = gtk::ScrolledWindow::builder()
                .child(list)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vexpand(true)
                .build();
            w.side.add_named(&scrolled, Some(name));
        }
        // Not as the placeholder of the list, which `remove_all` also takes away.
        let nothing = gtk::Label::builder()
            .label(tr("No results"))
            .css_classes(["dim-label"])
            .margin_top(24)
            .valign(gtk::Align::Start)
            .build();
        w.side.add_named(&nothing, Some("nothing"));
        let side = adw::ToolbarView::builder().content(&w.side).build();
        side.add_top_bar(&adw::HeaderBar::new());
        side.add_top_bar(&w.search);
        let content = adw::ToolbarView::builder().content(&w.stack).build();
        content.add_top_bar(&adw::HeaderBar::new());
        w.content.set_child(Some(&content));
        w.content.set_title(tr("Preferences"));

        w.split.set_sidebar(Some(&adw::NavigationPage::new(&side, tr("Preferences"))));
        w.split.set_content(Some(&w.content));
        w.split.set_min_sidebar_width(230.0);
        w.split.set_max_sidebar_width(280.0);
        w.split.set_sidebar_width_fraction(0.3);
        w.toasts.set_child(Some(&w.split));
        self.set_content(Some(&w.toasts));
        gtk::prelude::GtkWindowExt::set_focus(self, Some(&w.search));

        let narrow = adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            640.0,
            adw::LengthUnit::Sp,
        );
        let narrow = adw::Breakpoint::new(narrow);
        narrow.add_setter(&w.split, "collapsed", Some(&true.to_value()));
        self.add_breakpoint(narrow);

        self.connect_signals();
    }

    fn connect_signals(&self) {
        let w = self.imp();
        let d = self.downgrade();
        w.list.connect_row_selected(move |_, row| {
            let (Some(d), Some(row)) = (d.upgrade(), row) else { return };
            let page = d.imp().pages.borrow().get(row.index() as usize).cloned();
            if let Some(page) = page {
                d.show_page(&page);
            }
        });
        let d = self.downgrade();
        // Also when it was already selected: with one column, it is the way in.
        w.list.connect_row_activated(move |_, _| {
            if let Some(d) = d.upgrade() {
                d.imp().split.set_show_content(true);
            }
        });
        let d = self.downgrade();
        w.results.connect_row_activated(move |_, row| {
            if let Some(d) = d.upgrade() {
                d.open_result(row.index() as usize);
            }
        });

        let d = self.downgrade();
        // Not `search-changed`, which waits: Enter would open the previous result.
        w.search.connect_changed(move |_| {
            if let Some(d) = d.upgrade() {
                d.find();
            }
        });
        let d = self.downgrade();
        w.search.connect_activate(move |_| {
            if let Some(d) = d.upgrade() {
                d.open_result(0);
            }
        });
        let d = self.downgrade();
        w.search.connect_stop_search(move |entry| match d.upgrade() {
            Some(d) if entry.text().is_empty() => d.close(),
            _ => entry.set_text(""),
        });
        let keys = gtk::EventControllerKey::new();
        let d = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(d) = d.upgrade() else { return glib::Propagation::Proceed };
            let w = d.imp();
            let searching = !w.search.text().is_empty();
            let list = if searching { &w.results } else { &w.list };
            if !matches!(key, Key::Down | Key::KP_Down) {
                return glib::Propagation::Proceed;
            }
            // From the text to the list: the next page, or the first result.
            let at = list.selected_row().map_or(0, |r| r.index() + 1);
            if let Some(row) = list.row_at_index(at).or_else(|| list.row_at_index(at - 1)) {
                list.select_row(Some(&row));
                row.grab_focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        w.search.add_controller(keys);

        let keys = gtk::EventControllerKey::new();
        let d = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            let main = if cfg!(target_os = "macos") {
                ModifierType::META_MASK
            } else {
                ModifierType::CONTROL_MASK
            };
            let Some(d) = d.upgrade() else { return glib::Propagation::Proceed };
            if key == Key::Escape {
                d.close();
                return glib::Propagation::Stop;
            }
            if state.contains(main) && matches!(key, Key::f | Key::F) {
                d.imp().split.set_show_content(false);
                d.imp().search.grab_focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.add_controller(keys);
    }

    /// The one that is already open, if any.
    pub fn current() -> Option<Self> {
        OPEN.with(|o| o.upgrade()).filter(|d| d.is_visible())
    }

    /// Opens it over `window`, which can still be used.
    pub fn show_over(&self, window: &adw::ApplicationWindow) {
        self.set_application(window.application().as_ref());
        self.set_transient_for(Some(window));
        OPEN.with(|o| o.set(Some(self)));
        self.connect_close_request(|d| {
            let (width, height) = d.default_size();
            SIZE.set((width, height, d.is_maximized()));
            glib::Propagation::Proceed
        });
        self.present();
    }

    /// Calls `f` when going to another window, and with `true` when it closes.
    pub fn connect_left(&self, f: impl Fn(bool) + 'static) {
        let f = std::rc::Rc::new(f);
        let left = f.clone();
        self.connect_is_active_notify(move |d| {
            if !d.is_active() && d.is_visible() {
                left(false);
            }
        });
        self.connect_close_request(move |_| {
            f(true);
            glib::Propagation::Proceed
        });
    }

    /// Closes the one that is open, which saves it, whatever it has on top.
    pub fn close_current() {
        let Some(open) = Self::current() else { return };
        while let Some(dialog) = open.visible_dialog() {
            dialog.force_close();
            if open.visible_dialog().as_ref() == Some(&dialog) {
                break;
            }
        }
        open.close();
    }

    /// Adds a page, which goes where [`SECTIONS`] says according to its name.
    pub fn add(&self, page: &adw::PreferencesPage) {
        let w = self.imp();
        let name = page.name().unwrap_or_default();
        w.stack.add_named(page, Some(&name));
        let at = {
            let mut pages = w.pages.borrow_mut();
            let place_of = |p: &adw::PreferencesPage| place(&p.name().unwrap_or_default());
            let at = pages.partition_point(|p| place_of(p) <= place(&name));
            pages.insert(at, page.clone());
            at
        };
        let icon = page.icon_name().unwrap_or_default();
        w.list.insert(&sidebar_row(&icon, &page.title(), None), at as i32);
    }

    /// Page already added, to put more groups in it.
    pub fn page(&self, name: &str) -> Option<adw::PreferencesPage> {
        self.imp().stack.child_by_name(name).and_downcast()
    }

    pub fn add_toast(&self, toast: adw::Toast) {
        self.imp().toasts.add_toast(toast);
    }

    /// Call it with every page added: draws the headings and opens the page `open`, or the first.
    pub fn ready(&self, open: Option<&str>) {
        let w = self.imp();
        let sections: Vec<usize> =
            w.pages.borrow().iter().map(|p| place(&p.name().unwrap_or_default()).0).collect();
        w.list.set_header_func(move |row, _| {
            let at = row.index() as usize;
            let Some(section) = sections.get(at) else { return };
            if at > 0 && sections[at - 1] == *section {
                return row.set_header(gtk::Widget::NONE);
            }
            let heading = gtk::Label::builder()
                .label(tr(SECTIONS[*section].0))
                .xalign(0.0)
                .margin_top(if at == 0 { 6 } else { 18 })
                .margin_bottom(6)
                .margin_start(12)
                .css_classes(["caption-heading", "dim-label"])
                .build();
            row.set_header(Some(&heading));
        });
        self.open_page(open);
    }

    /// Opens the page `open`, or the first.
    pub fn open_page(&self, open: Option<&str>) {
        let w = self.imp();
        let at = open.and_then(|n| {
            w.pages.borrow().iter().position(|p| p.name().is_some_and(|name| name == n))
        });
        w.list.select_row(w.list.row_at_index(at.unwrap_or(0) as i32).as_ref());
        // With one column, start at the list of pages unless one was asked for.
        w.split.set_show_content(open.is_some());
        self.reveal_page();
    }

    /// Scrolls the column to the page on screen.
    fn reveal_page(&self) {
        let list = &self.imp().list;
        after_layout(list.upcast_ref(), |list| {
            let Some(list) = list.downcast_ref::<gtk::ListBox>() else { return };
            let (Some(a), Some(row)) = (list.adjustment(), list.selected_row()) else { return };
            if let Some(r) = row.compute_bounds(list) {
                a.clamp_page(f64::from(r.y()), f64::from(r.y() + r.height()));
            }
        });
    }

    fn show_page(&self, page: &adw::PreferencesPage) {
        let w = self.imp();
        w.stack.set_visible_child(page);
        w.content.set_title(&page.title());
    }

    /// Fills in the results. The rows are looked at each time: some lists change while open.
    fn find(&self) {
        let w = self.imp();
        let query = fold(&w.search.text());
        let words: Vec<&str> = query.split_whitespace().collect();
        w.results.remove_all();
        w.found.take();
        if words.is_empty() {
            w.side.set_visible_child_name("pages");
            self.reveal_page();
            return;
        }
        let mut all = Vec::new();
        for page in w.pages.borrow().iter() {
            let (name, title) = (page.name().unwrap_or_default().into(), page.title().into());
            all.push(Entry {
                text: (fold(&page.title()), String::new()),
                title: page.title().into(),
                path: tr(SECTIONS[place(&page.name().unwrap_or_default()).0].0).into(),
                icon: page.icon_name(),
                page: page.name().unwrap_or_default().into(),
                target: page.clone().upcast(),
            });
            collect(page.upcast_ref(), &(name, title), "", &mut all);
        }
        let mut found: Vec<(u32, Entry)> = all
            .into_iter()
            .filter_map(|e| Some((score(&words, &e.text.0, &e.text.1)?, e)))
            .collect();
        // It keeps the order of the pages among equals.
        found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        found.truncate(MAX_RESULTS);
        let found: Vec<Entry> = found.into_iter().map(|(_, e)| e).collect();
        w.side.set_visible_child_name(if found.is_empty() { "nothing" } else { "results" });
        for e in &found {
            let icon = e.icon.as_deref().unwrap_or("view-list-symbolic");
            w.results.append(&sidebar_row(icon, &e.title, Some(&e.path)));
        }
        w.found.replace(found);
    }

    /// Goes to a result: opens its page, scrolls to it and highlights it for a moment.
    fn open_result(&self, at: usize) {
        let w = self.imp();
        let Some((page, target)) =
            w.found.borrow().get(at).map(|e| (e.page.clone(), e.target.clone()))
        else {
            return;
        };
        let row = w.pages.borrow().iter().position(|p| p.name().is_some_and(|n| n == page));
        if let Some(row) = row {
            w.list.select_row(w.list.row_at_index(row as i32).as_ref());
        }
        w.results.select_row(w.results.row_at_index(at as i32).as_ref());
        w.split.set_show_content(true);
        if target.is::<adw::PreferencesPage>() {
            return;
        }
        let mut parent = target.parent();
        while let Some(p) = parent {
            if let Some(expander) = p.downcast_ref::<adw::ExpanderRow>() {
                expander.set_expanded(true);
            }
            parent = p.parent();
        }
        target.add_css_class("found-setting");
        let t = target.downgrade();
        glib::timeout_add_local_once(HIGHLIGHT, move || {
            if let Some(t) = t.upgrade() {
                t.remove_css_class("found-setting");
            }
        });
        after_layout(&target, scroll_to);
    }
}

/// Calls `f` in a moment: what has just been shown has no size until the next frame.
fn after_layout(widget: &gtk::Widget, f: impl Fn(&gtk::Widget) + 'static) {
    let frames = std::cell::Cell::new(0);
    widget.add_tick_callback(move |widget, _| {
        frames.set(frames.get() + 1);
        if frames.get() < 3 {
            return glib::ControlFlow::Continue;
        }
        f(widget);
        glib::ControlFlow::Break
    });
}

/// Leaves `target` in the middle of its page, as far as possible.
fn scroll_to(target: &gtk::Widget) {
    let Some(scrolled) =
        target.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>()
    else {
        return;
    };
    let Some(bounds) = target.compute_bounds(&scrolled) else { return };
    let a = scrolled.vadjustment();
    let height = f64::from(bounds.height()).min(a.page_size());
    a.set_value(a.value() + f64::from(bounds.y()) - (a.page_size() - height) / 2.0);
}

fn load_css() {
    let Some(display) = gtk::gdk::Display::default() else { return };
    let css = gtk::CssProvider::new();
    css.load_from_string(
        "row.found-setting { background-color: alpha(@accent_bg_color, 0.25); }
         preferencesgroup.found-setting > box > .header { color: @accent_color; }",
    );
    gtk::style_context_add_provider_for_display(
        &display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_page_has_one_place() {
        let mut names: Vec<_> = SECTIONS.iter().flat_map(|(_, p)| p.iter()).collect();
        let all = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all);
        assert!(place("general") < place("keyboard") && place("keyboard") < place("reading"));
        assert!(place("api") < place("a new one"));
    }

    #[test]
    fn the_title_counts_more_than_the_rest() {
        let s = |q: &str, title: &str, others: &str| {
            let q = fold(q);
            score(&q.split_whitespace().collect::<Vec<_>>(), &fold(title), &fold(others))
        };
        let others = "Sistema, claro u oscuro Apariencia › Colores";
        assert!(s("tema", "Tema", others) > s("tema", "Sistema", ""));
        assert!(s("sistema", "Sistema", "") > s("sistema", "Tema", others));
        assert!(s("OSCURO", "Tema", others).is_some());
        assert!(s("tema apariencia", "Tema", others).is_some());
        assert_eq!(s("curo", "Tema", others), None);
        assert_eq!(s("tema correo", "Tema", others), None);
        assert_eq!(s("notificacion", "Notificación", ""), Some(8));
    }
}
