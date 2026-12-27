// SPDX-License-Identifier: GPL-3.0-or-later
//! Sidebar of the tasks view: the lists, and how to create, rename and delete them.

use crate::dialogs::{ask, confirm, name_row};
use crate::icons::RowIcon;
use crate::palette::{self, Item};
use crate::run_bg;
use crate::tasks_view::{Source, TasksView};
use adw::prelude::*;
use gtk::{gdk, glib};
use rustlook_core::{Task, TaskList};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(classes.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        .build()
}

fn row(icon: &impl IsA<gtk::Widget>, name: &str, open: u32) -> gtk::ListBoxRow {
    let b = gtk::Box::builder().spacing(8).margin_top(4).margin_bottom(4).build();
    b.append(icon);
    b.append(&label(name, &[]));
    if open > 0 {
        b.append(&gtk::Label::builder().label(open.to_string()).css_classes(["dim-label"]).build());
    }
    gtk::ListBoxRow::builder().child(&b).build()
}

fn heading(name: &str) -> gtk::ListBoxRow {
    gtk::ListBoxRow::builder()
        .child(&label(name, &["heading", "dim-label"]))
        .selectable(false)
        .activatable(false)
        .margin_top(8)
        .build()
}

/// Colours of the labels: those of the mail labels with the same name.
pub(crate) struct LabelColors(HashMap<String, String>);

impl LabelColors {
    pub(crate) fn new(service: &Service) -> Self {
        let labels = service.store().labels().unwrap_or_default();
        Self(labels.into_iter().map(|l| (l.name.to_lowercase(), l.color)).collect())
    }

    pub(crate) fn of(&self, name: &str) -> &str {
        self.0.get(&name.to_lowercase()).map_or("#9a9996", String::as_str)
    }
}

/// Labels of the tasks, by name, with how many open ones they have.
fn used_labels(tasks: &[Task]) -> Vec<(String, u32)> {
    // Capital letters do not tell labels apart: the first one found gives the name.
    let mut found: BTreeMap<String, (String, u32)> = BTreeMap::new();
    for t in tasks {
        for l in &t.task.labels {
            let entry = found.entry(l.to_lowercase()).or_insert_with(|| (l.clone(), 0));
            entry.1 += u32::from(t.task.status.is_open());
        }
    }
    found.into_values().collect()
}

/// Page with the lists, the sync button and "New list".
pub(crate) fn sidebar(view: &Rc<TasksView>, sync: &gtk::Button) -> adw::NavigationPage {
    let header = adw::HeaderBar::new();
    header.pack_start(sync);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&view.sidebar)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let new = gtk::Button::builder()
        .child(&crate::icons::content("list-add-symbolic", tr("New list")))
        .css_classes(["flat"])
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    let content = adw::ToolbarView::new();
    content.add_top_bar(&header);
    content.set_content(Some(&scroll));
    content.add_bottom_bar(&new);

    let v = view.clone();
    new.connect_clicked(move |_| v.new_list_dialog());
    let v = Rc::downgrade(view);
    palette::offer(&new, "list-add-symbolic", tr("New list"), tr("Tasks"), move || {
        if let Some(v) = v.upgrade() {
            v.new_list_dialog()
        }
    });
    let v = Rc::downgrade(view);
    palette::provide(&new, move || v.upgrade().map(|v| v.palette_items()).unwrap_or_default());
    let v = view.clone();
    view.sidebar.connect_row_selected(move |_, row| {
        let Some(row) = row else { return };
        let source = v.rows.borrow().get(row.index() as usize).cloned().flatten();
        let Some(source) = source else { return };
        // Apart: `refresh` reads it again.
        let changed = *v.source.borrow() != source;
        if changed {
            v.source.replace(source);
            v.refresh();
        }
    });
    let v = view.clone();
    view.sidebar.connect_row_activated(move |_, _| v.split.set_show_content(true));

    let (menu, delete) = list_menu(view);
    view.list_menu.set_popover(Some(&menu));
    let _ = view.list_delete.set(delete);
    context_menu(view, &scroll);

    adw::NavigationPage::builder().title(tr("Lists")).child(&content).build()
}

/// Right click, long press or the Menu key on a list: chooses it and opens its menu.
fn context_menu(view: &Rc<TasksView>, scroll: &gtk::ScrolledWindow) {
    let open = {
        let (weak, scroll) = (Rc::downgrade(view), scroll.downgrade());
        move |row: Option<gtk::ListBoxRow>, at: Option<(f64, f64)>| -> bool {
            let (Some(v), Some(scroll), Some(row)) = (weak.upgrade(), scroll.upgrade(), row) else {
                return false;
            };
            let source = v.rows.borrow().get(row.index() as usize).cloned().flatten();
            let Some(Source::List(_)) = source else { return false };
            // From here on `row` may be gone: choosing the list draws the sidebar again.
            let (x, y) = at.unwrap_or((0.0, row.height().into()));
            let from: &gtk::Widget =
                if at.is_some() { v.sidebar.upcast_ref() } else { row.upcast_ref() };
            let point = gtk::graphene::Point::new(x as f32, y as f32);
            let point = from.compute_point(&scroll, &point);
            v.sidebar.select_row(Some(&row));
            let (menu, _) = list_menu(&v);
            menu.set_parent(&scroll);
            menu.set_has_arrow(false);
            menu.set_halign(gtk::Align::Start);
            if let Some(p) = point {
                let rect = gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1);
                menu.set_pointing_to(Some(&rect));
            }
            menu.connect_closed(|m| {
                let m = m.clone();
                glib::idle_add_local_once(move || m.unparent());
            });
            menu.popup();
            true
        }
    };
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    let (list, f) = (view.sidebar.downgrade(), open.clone());
    click.connect_pressed(move |g, _, x, y| {
        if f(list.upgrade().and_then(|l| l.row_at_y(y as i32)), Some((x, y))) {
            g.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    view.sidebar.add_controller(click);
    let hold = gtk::GestureLongPress::builder().touch_only(true).build();
    let (list, f) = (view.sidebar.downgrade(), open.clone());
    hold.connect_pressed(move |g, x, y| {
        if f(list.upgrade().and_then(|l| l.row_at_y(y as i32)), Some((x, y))) {
            g.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    view.sidebar.add_controller(hold);
    let keys = gtk::EventControllerKey::new();
    let list = view.sidebar.downgrade();
    keys.connect_key_pressed(move |_, key, _, mods| {
        let menu = key == gdk::Key::Menu
            || (key == gdk::Key::F10 && mods.contains(gdk::ModifierType::SHIFT_MASK));
        let row = list.upgrade().and_then(|l| l.focus_child()).and_downcast();
        if menu && open(row, None) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
    });
    view.sidebar.add_controller(keys);
}

/// Menu of the chosen list, and its "Delete" item. The header button keeps the same one: GTK can crash when the menu of
/// a button is replaced.
fn list_menu(view: &Rc<TasksView>) -> (gtk::Popover, gtk::Button) {
    let (popover, items) = crate::icons::empty_menu();
    let add = |icon: &str, text: &str, run: fn(&Rc<TasksView>, TaskList)| {
        let weak = Rc::downgrade(view);
        let item = crate::icons::content(icon, text);
        let item = crate::icons::menu_item(&popover, &item, move |_| {
            let Some(v) = weak.upgrade() else { return };
            if let Some(l) = v.chosen() {
                run(&v, l);
            }
        });
        items.append(&item);
        item
    };
    add("document-edit-symbolic", tr("Rename…"), TasksView::rename_list_dialog);
    let delete = add("user-trash-symbolic", tr("Delete list…"), TasksView::delete_list_dialog);
    delete.set_visible(view.chosen().is_some_and(|l| deletable(&l)));
    (popover, delete)
}

/// One that is also a calendar would take its events with it.
fn deletable(list: &TaskList) -> bool {
    !list.calendar.events
}

impl TasksView {
    /// The chosen list, unless the tasks of several are shown.
    pub(crate) fn chosen_list(&self) -> Option<i64> {
        match *self.source.borrow() {
            Source::List(id) => Some(id),
            _ => None,
        }
    }

    fn chosen(&self) -> Option<TaskList> {
        self.service.store().task_list(self.chosen_list()?).ok()
    }

    pub(crate) fn refresh_lists(&self, lists: &[TaskList], tasks: &[Task]) {
        let chosen = lists.iter().find(|l| Some(l.calendar.id) == self.chosen_list());
        let labels = used_labels(tasks);
        let gone = match &*self.source.borrow() {
            Source::All => false,
            Source::List(_) => chosen.is_none(),
            Source::Label(l) => !labels.iter().any(|(name, _)| name == l),
        };
        if gone {
            self.source.replace(Source::All);
        }
        self.list_menu.set_visible(chosen.is_some());
        if let Some(b) = self.list_delete.get() {
            b.set_visible(chosen.is_some_and(deletable));
        }

        // Selecting a row takes the focus, which may be where tasks are typed.
        let focus = self.sidebar.root().and_then(|r| r.focus());
        let focus = focus.filter(|f| !f.is_ancestor(&self.sidebar));
        while let Some(r) = self.sidebar.row_at_index(0) {
            self.sidebar.remove(&r);
        }
        let mut rows = vec![Some(Source::All)];
        let open = lists.iter().map(|l| l.open).sum();
        self.sidebar.append(&row(
            &gtk::Image::from_icon_name("object-select-symbolic"),
            tr("All tasks"),
            open,
        ));
        // By place, with headings only if there are several.
        let mut places = vec![(None, tr("On this computer").to_string())];
        for a in self.service.dav_accounts().unwrap_or_default() {
            places.push((Some(a.id), a.name));
        }
        places.retain(|(id, _)| lists.iter().any(|l| l.calendar.dav_account_id == *id));
        for (id, name) in &places {
            if places.len() > 1 {
                self.sidebar.append(&heading(name));
                rows.push(None);
            }
            for l in lists.iter().filter(|l| l.calendar.dav_account_id == *id) {
                let name = &l.calendar.calendar.name;
                self.sidebar.append(&row(
                    &gtk::Image::from_icon_name("view-list-symbolic"),
                    name,
                    l.open,
                ));
                rows.push(Some(Source::List(l.calendar.id)));
            }
        }
        if !labels.is_empty() {
            self.sidebar.append(&heading(tr("Labels")));
            rows.push(None);
            let colors = LabelColors::new(&self.service);
            for (name, open) in labels {
                let dot = crate::labels::dot(colors.of(&name));
                self.sidebar.append(&row(&dot, &name, open));
                rows.push(Some(Source::Label(name)));
            }
        }
        let chosen = rows.iter().position(|r| r.as_ref() == Some(&*self.source.borrow()));
        let chosen = chosen.unwrap_or(0);
        *self.rows.borrow_mut() = rows;
        if let Some(r) = self.sidebar.row_at_index(chosen as i32) {
            self.sidebar.select_row(Some(&r));
        }
        if let Some(f) = focus {
            f.grab_focus();
        }
    }

    pub(crate) fn toast(&self, text: &str) {
        // Names of lists are not markup.
        self.toasts.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
    }

    /// Runs a change in the background (it may need the server) and draws the view again.
    fn change_lists<T: Send + 'static>(
        self: &Rc<Self>,
        work: impl Future<Output = rustlook_service::Result<T>> + Send + 'static,
        done: impl FnOnce(&Rc<Self>, T) + 'static,
    ) {
        let v = self.clone();
        glib::spawn_future_local(async move {
            match run_bg(async move { work.await.map_err(|e| e.to_string()) }).await {
                Ok(r) => done(&v, r),
                Err(e) => v.toast(&e),
            }
            v.refresh();
        });
    }

    /// What can be done with the chosen list, while the view is on screen.
    fn palette_items(self: &Rc<Self>) -> Vec<Item> {
        let Some(list) = self.chosen().filter(|_| self.sidebar.is_mapped()) else {
            return Vec::new();
        };
        let item = |icon: &str, title: &str, run: fn(&Rc<TasksView>, TaskList)| {
            let (weak, list) = (Rc::downgrade(self), list.clone());
            Item::new(icon, title.into(), list.calendar.calendar.name.clone(), move || {
                let Some(v) = weak.upgrade() else { return false };
                run(&v, list.clone());
                true
            })
        };
        let mut items =
            vec![item("document-edit-symbolic", tr("Rename…"), Self::rename_list_dialog)];
        if deletable(&list) {
            items.push(item("user-trash-symbolic", tr("Delete list…"), Self::delete_list_dialog));
        }
        items
    }

    fn new_list_dialog(self: &Rc<Self>) {
        // On this computer, or in an account that stores tasks.
        let accounts = self.service.task_list_accounts().unwrap_or_default();
        let mut places = vec![None];
        let mut names = vec![tr("On this computer")];
        for a in &accounts {
            places.push(Some(a.id));
            names.push(&a.name);
        }
        // Next to the chosen one.
        let start = self
            .chosen_list()
            .and_then(|id| self.service.store().calendar(id).ok()?.dav_account_id);
        let name = name_row("");
        let place = adw::ComboRow::builder()
            .title(tr("Store it"))
            .model(&gtk::StringList::new(&names))
            .selected(places.iter().position(|p| *p == start).unwrap_or(0) as u32)
            .visible(places.len() > 1)
            .build()
            .with_icon("folder-symbolic");
        let (v, n, p) = (self.clone(), name.clone(), place.clone());
        let rows = [name.upcast_ref::<gtk::Widget>(), place.upcast_ref()];
        ask(&self.toasts, tr("New list"), tr("Create"), &name, &rows, move || {
            let account = places.get(p.selected() as usize).cloned().flatten();
            let (svc, name) = (v.service.clone(), n.text().to_string());
            v.change_lists(async move { svc.create_task_list(&name, account).await }, |v, l| {
                v.source.replace(Source::List(l.calendar.id));
                v.split.set_show_content(true);
            });
        });
    }

    fn rename_list_dialog(self: &Rc<Self>, list: TaskList) {
        let id = list.calendar.id;
        let name = name_row(&list.calendar.calendar.name);
        let (v, n) = (self.clone(), name.clone());
        let rows = [name.upcast_ref::<gtk::Widget>()];
        ask(&self.toasts, tr("Rename list"), tr("Rename"), &name, &rows, move || {
            let (svc, name) = (v.service.clone(), n.text().to_string());
            v.change_lists(async move { svc.rename_task_list(id, &name).await }, |_, _| {});
        });
    }

    fn delete_list_dialog(self: &Rc<Self>, list: TaskList) {
        let id = list.calendar.id;
        let heading = trf!("Delete the list “{}”?", list.calendar.calendar.name);
        let mut body = match list.total {
            0 => tr("It has no tasks.").to_string(),
            1 => tr("Its task will be deleted too.").into(),
            n => trf!("Its {n} tasks, completed ones included, will be deleted too.", n = n),
        };
        if list.calendar.dav_account_id.is_some() {
            body += "\n";
            body += tr("It will also be deleted from the server.");
        }
        let v = self.clone();
        confirm(&self.toasts, &heading, &body, tr("Delete"), move || {
            let svc = v.service.clone();
            v.change_lists(async move { svc.delete_task_list(id).await }, |v, ()| {
                v.toast(tr("List deleted"));
            });
        });
    }
}
