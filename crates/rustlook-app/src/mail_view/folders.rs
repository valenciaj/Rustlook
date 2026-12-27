// SPDX-License-Identifier: GPL-3.0-or-later
//! Managing folders from the sidebar: right click (or the Menu key) on a folder, and "New
//! folder…" in the main menu.

use super::{Entry, MailView, display_name};
use crate::icons::RowIcon;
use crate::run_bg;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use rustlook_core::{Folder, FolderRole};
use rustlook_i18n::{tr, trf};
use rustlook_service::folders::{FolderDeletion, readable_path};
use std::rc::Rc;

/// Application action of the main menu.
const NEW_FOLDER: &str = "new-folder";

/// Name for choosing among all the folders: with the ones it is inside of.
pub(super) fn full_name(f: &Folder) -> String {
    if f.role.is_some() { display_name(f) } else { readable_path(f) }
}

impl MailView {
    pub(super) fn setup_folder_menu(self: &Rc<Self>) {
        if let Some(app) = gio::Application::default() {
            let action = gio::SimpleAction::new(NEW_FOLDER, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(v) = weak.upgrade() {
                    v.new_folder_dialog(None);
                }
            });
            app.add_action(&action);
        }
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |g, _, x, y| {
            let Some(v) = weak.upgrade() else { return };
            if let Some(row) = v.folders.row_at_y(y as i32)
                && v.folder_menu(&row, Some((x, y)))
            {
                g.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        self.folders.add_controller(click);
        let hold = gtk::GestureLongPress::builder().touch_only(true).build();
        let weak = Rc::downgrade(self);
        hold.connect_pressed(move |g, x, y| {
            let Some(v) = weak.upgrade() else { return };
            if let Some(row) = v.folders.row_at_y(y as i32)
                && v.folder_menu(&row, Some((x, y)))
            {
                g.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        self.folders.add_controller(hold);
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let menu = key == gdk::Key::Menu
                || (key == gdk::Key::F10 && mods.contains(gdk::ModifierType::SHIFT_MASK));
            let shown = menu
                && weak.upgrade().is_some_and(|v| {
                    let row = v.folders.focus_child().and_downcast::<gtk::ListBoxRow>();
                    row.is_some_and(|r| v.folder_menu(&r, None))
                });
            if shown { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        self.folders.add_controller(keys);
    }

    /// Opens the menu of a row, at `at` (coordinates of the list) or under it. `false` if the row
    /// is not a folder.
    fn folder_menu(self: &Rc<Self>, row: &gtk::ListBoxRow, at: Option<(f64, f64)>) -> bool {
        let entry = self.entries.borrow().get(row.index() as usize).copied().flatten();
        let Some(Entry::Folder(id)) = entry else { return false };
        let Ok(folder) = self.service.store().folder(id) else { return false };
        // Not on the list: its rows are rebuilt on every sync, also with the menu open.
        let Some(parent) = self.folders.ancestor(gtk::ScrolledWindow::static_type()) else {
            return false;
        };

        let mut items = vec![("folder-new-symbolic", tr("New subfolder…"), "folder.new")];
        if folder.role.is_none() {
            items.push(("document-edit-symbolic", tr("Rename…"), "folder.rename"));
            items.push(("user-trash-symbolic", tr("Delete folder…"), "folder.delete"));
        }
        items.push((crate::exporter::ICON, tr("Export…"), "folder.export"));
        if folder.role == Some(FolderRole::Trash) {
            items.push(("user-trash-symbolic", tr("Empty Trash…"), "folder.empty"));
        }
        let actions = gio::SimpleActionGroup::new();
        let add = |name: &str, run: fn(&Rc<Self>, Folder)| {
            let action = gio::SimpleAction::new(name, None);
            let (weak, folder) = (Rc::downgrade(self), folder.clone());
            action.connect_activate(move |_, _| {
                if let Some(v) = weak.upgrade() {
                    run(&v, folder.clone());
                }
            });
            actions.add_action(&action);
        };
        add("new", |v, f| v.new_folder_dialog(Some(f)));
        add("rename", Self::rename_folder_dialog);
        add("delete", Self::delete_folder_dialog);
        add("empty", Self::empty_trash_dialog);
        add("export", |v, f| v.export_dialog(Some(Entry::Folder(f.id))));

        let menu = crate::icons::menu(&items);
        menu.insert_action_group("folder", Some(&actions));
        menu.set_parent(&parent);
        menu.set_has_arrow(false);
        menu.set_halign(gtk::Align::Start);
        let (source, x, y, height) = match at {
            Some((x, y)) => (self.folders.upcast_ref::<gtk::Widget>(), x, y, 1),
            None => (row.upcast_ref(), 0.0, 0.0, row.height()),
        };
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        if let Some(p) = source.compute_point(&parent, &point) {
            let rect = gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, height);
            menu.set_pointing_to(Some(&rect));
        }
        menu.connect_closed(|m| {
            // Afterwards: the chosen item still has to find its action.
            let m = m.clone();
            glib::idle_add_local_once(move || m.unparent());
        });
        menu.popup();
        true
    }

    /// Runs a change of folders in the background and reloads the sidebar.
    fn change_folders<T: Send + 'static>(
        self: &Rc<Self>,
        work: impl Future<Output = rustlook_service::Result<T>> + Send + 'static,
        done: impl FnOnce(&Rc<Self>, T) + 'static,
    ) {
        let v = self.clone();
        v.spinner.set_visible(true);
        glib::spawn_future_local(async move {
            let res = run_bg(async move { work.await.map_err(|e| e.to_string()) }).await;
            // A sync may be running, with the same spinner.
            v.spinner.set_visible(!v.sync_button.is_sensitive());
            // Also after a failure: part of it may have been done.
            v.close_missing_message();
            v.load_folders();
            match res {
                Ok(r) => done(&v, r),
                Err(e) => v.toast(&e),
            }
        });
    }

    /// Empties the reader if its message has gone with its folder.
    fn close_missing_message(&self) {
        let open = self.current_message.borrow().as_ref().map(|(m, _)| m.id);
        let missing = open.is_some_and(|id| self.service.store().message(id).is_err());
        if missing {
            self.clear_reader();
        }
    }

    /// Asks for the name and the place of a new folder; inside `parent` to start with.
    fn new_folder_dialog(self: &Rc<Self>, parent: Option<Folder>) {
        // Top level of each account, followed by its folders.
        let accounts = self.accounts.borrow().clone();
        let mut places: Vec<(i64, Option<i64>)> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for a in &accounts {
            places.push((a.id, None));
            names.push(match accounts.len() {
                1 => tr("Top level").into(),
                _ => a.email.clone(),
            });
            for f in self.service.store().folders(a.id).unwrap_or_default() {
                places.push((a.id, Some(f.id)));
                names.push(match accounts.len() {
                    1 => full_name(&f),
                    _ => format!("{} › {}", a.email, full_name(&f)),
                });
            }
        }
        if places.is_empty() {
            return;
        }
        let start = match &parent {
            Some(p) => (p.account_id, Some(p.id)),
            None => (self.default_account(), None),
        };
        let name = name_row("");
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let place = adw::ComboRow::builder()
            .title(tr("Inside"))
            .model(&gtk::StringList::new(&names))
            .selected(places.iter().position(|p| *p == start).unwrap_or(0) as u32)
            .build()
            .with_icon("folder-symbolic");
        let v = self.clone();
        let (n, p) = (name.clone(), place.clone());
        ask(
            self,
            tr("New folder"),
            tr("Create"),
            &name,
            &[name.upcast_ref(), place.upcast_ref()],
            {
                move || {
                    let Some(&(account, parent)) = places.get(p.selected() as usize) else {
                        return;
                    };
                    let (svc, name) = (v.service.clone(), n.text().to_string());
                    v.change_folders(
                        async move { svc.create_folder(account, parent, &name).await },
                        |v, f| v.toast(&trf!("Folder “{}” created", f.name)),
                    );
                }
            },
        );
    }

    fn rename_folder_dialog(self: &Rc<Self>, folder: Folder) {
        let name = name_row(&folder.name);
        let v = self.clone();
        let n = name.clone();
        ask(self, tr("Rename folder"), tr("Rename"), &name, &[name.upcast_ref()], move || {
            let (svc, name) = (v.service.clone(), n.text().to_string());
            v.change_folders(async move { svc.rename_folder(folder.id, &name).await }, |v, f| {
                v.toast(&trf!("The folder is now called “{}”", f.name));
            });
        });
    }

    fn delete_folder_dialog(self: &Rc<Self>, folder: Folder) {
        let v = self.clone();
        let svc = self.service.clone();
        self.spinner.set_visible(true);
        glib::spawn_future_local(async move {
            let id = folder.id;
            let res =
                run_bg(async move { svc.folder_deletion(id).await.map_err(|e| e.to_string()) })
                    .await;
            v.spinner.set_visible(!v.sync_button.is_sensitive());
            let what = match res {
                Ok(w) => w,
                Err(e) => return v.toast(&e),
            };
            let heading = trf!("Delete the folder “{}”?", folder.name);
            let v2 = v.clone();
            confirm(&v, &heading, &deletion_text(&what), tr("Delete"), move || {
                let svc = v2.service.clone();
                let to_trash = what.messages > 0 && !what.forever;
                let work = async move {
                    svc.delete_folder(id).await?;
                    // So that its messages are seen in the Trash. Not with the sync of the view,
                    // which would announce them as new mail.
                    if to_trash && let Err(e) = svc.sync_account(folder.account_id).await {
                        tracing::warn!(error = %e, "sync after deleting a folder");
                    }
                    Ok(())
                };
                v2.change_folders(work, |v, ()| v.toast(tr("Folder deleted")));
            });
        });
    }

    fn empty_trash_dialog(self: &Rc<Self>, folder: Folder) {
        let v = self.clone();
        let body = tr("Everything in it, including its subfolders, will be deleted permanently.");
        confirm(self, tr("Empty the Trash?"), body, tr("Empty Trash"), move || {
            let svc = v.service.clone();
            v.change_folders(async move { svc.empty_trash(folder.id).await }, |v, _| {
                v.toast(tr("The Trash is empty"));
            });
        });
    }

    fn toast(&self, text: &str) {
        // Names of folders are not markup.
        self.toasts.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
    }
}

/// What the user loses by deleting the folder.
fn deletion_text(d: &FolderDeletion) -> String {
    let mut lines = Vec::new();
    match (d.messages, d.forever) {
        (0, _) => lines.push(tr("It has no messages.").to_string()),
        (1, false) => lines.push(tr("Its message will go to the Trash.").into()),
        (n, false) => lines.push(trf!("Its {n} messages will go to the Trash.", n = n)),
        (1, true) => lines.push(tr("Its message will be deleted permanently.").into()),
        (n, true) => lines.push(trf!("Its {n} messages will be deleted permanently.", n = n)),
    }
    match d.subfolders {
        0 => {}
        1 => lines.push(tr("Its subfolder will be deleted too.").into()),
        n => lines.push(trf!("Its {n} subfolders will be deleted too.", n = n)),
    }
    match d.rules {
        0 => {}
        1 => lines.push(tr("The rule that moves mail to it will be deleted too.").into()),
        n => lines.push(trf!("The {n} rules that move mail to it will be deleted too.", n = n)),
    }
    lines.join("\n")
}

fn name_row(text: &str) -> adw::EntryRow {
    adw::EntryRow::builder()
        .title(tr("Name"))
        .text(text)
        .activates_default(true)
        .build()
        .with_icon("document-edit-symbolic")
}

/// Dialog with some rows; it can only be accepted with a name.
fn ask(
    view: &MailView,
    heading: &str,
    accept: &str,
    name: &adw::EntryRow,
    rows: &[&gtk::Widget],
    run: impl Fn() + 'static,
) {
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    for r in rows {
        list.append(*r);
    }
    let alert = adw::AlertDialog::builder().heading(heading).extra_child(&list).build();
    alert.add_responses(&[("cancel", tr("Cancel")), ("ok", accept)]);
    alert.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("ok"));
    alert.set_close_response("cancel");
    let valid = |n: &adw::EntryRow| !n.text().trim().is_empty();
    alert.set_response_enabled("ok", valid(name));
    let weak = alert.downgrade();
    name.connect_changed(move |n| {
        if let Some(a) = weak.upgrade() {
            a.set_response_enabled("ok", valid(n));
        }
    });
    alert.connect_response(Some("ok"), move |_, _| run());
    alert.present(Some(&view.toasts));
    name.grab_focus();
}

fn confirm(view: &MailView, heading: &str, body: &str, accept: &str, run: impl Fn() + 'static) {
    let alert = adw::AlertDialog::new(Some(heading), Some(body));
    alert.add_responses(&[("cancel", tr("Cancel")), ("ok", accept)]);
    alert.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");
    alert.connect_response(Some("ok"), move |_, _| run());
    alert.present(Some(&view.toasts));
}
