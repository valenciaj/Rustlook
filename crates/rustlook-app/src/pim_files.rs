// SPDX-License-Identifier: GPL-3.0-or-later
//! Menu to import and export contacts (`.vcf`) and calendars (`.ics`).

use crate::icons::{self, RowIcon};
use crate::palette;
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_core::NewCalendar;
use rustlook_i18n::{tr, trf};
use rustlook_service::pim_files::{self, CalendarFile, CardFile};
use rustlook_service::{Result, Service};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Contacts,
    Calendar,
}

/// A file already read, waiting to know where it goes.
enum Contents {
    Contacts(CardFile),
    Calendar(CalendarFile),
}

struct Files {
    kind: Kind,
    service: Arc<Service>,
    toasts: adw::ToastOverlay,
    refresh: Box<dyn Fn()>,
}

/// Button with the menu. `refresh` is called after importing.
pub fn button(
    kind: Kind,
    service: &Arc<Service>,
    toasts: &adw::ToastOverlay,
    refresh: impl Fn() + 'static,
) -> gtk::MenuButton {
    let files = Rc::new(Files {
        kind,
        service: service.clone(),
        toasts: toasts.clone(),
        refresh: Box::new(refresh),
    });
    let (popover, list) = icons::empty_menu();
    let import = icons::content("document-open-symbolic", tr("Import…"));
    let export = icons::content("document-save-symbolic", tr("Export…"));
    let f = files.clone();
    list.append(&icons::menu_item(&popover, &import, move |_| f.choose_file()));
    let f = files.clone();
    list.append(&icons::menu_item(&popover, &export, move |_| f.export()));
    let place = match kind {
        Kind::Contacts => tr("Import and export contacts"),
        Kind::Calendar => tr("Import and export calendars"),
    };
    let button = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(place)
        .popover(&popover)
        .build();
    let f = files.clone();
    palette::offer(&button, "document-open-symbolic", tr("Import…"), place, move || {
        f.choose_file()
    });
    palette::offer(&button, "document-save-symbolic", tr("Export…"), place, move || {
        files.export()
    });
    button
}

/// Asks which calendar or address book, with a list of names.
fn picker(title: &str, icon: &str, names: &[String]) -> (gtk::ListBox, adw::ComboRow) {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&names))
        .build()
        .with_icon(icon);
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.append(&row);
    (list, row)
}

impl Files {
    fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(text));
    }

    fn window(&self) -> Option<gtk::Window> {
        self.toasts.root().and_downcast()
    }

    fn icon(&self) -> &'static str {
        match self.kind {
            Kind::Contacts => "x-office-address-book-symbolic",
            Kind::Calendar => "x-office-calendar-symbolic",
        }
    }

    fn row_title(&self) -> &'static str {
        match self.kind {
            Kind::Contacts => tr("Address book"),
            Kind::Calendar => tr("Calendar"),
        }
    }

    /// Calendars or address books, by id.
    fn collections(&self) -> Vec<(i64, String)> {
        let store = self.service.store();
        match self.kind {
            Kind::Contacts => store
                .address_books()
                .unwrap_or_default()
                .into_iter()
                .map(|b| (b.id, b.name))
                .collect(),
            Kind::Calendar => store
                .calendars()
                .unwrap_or_default()
                .into_iter()
                .map(|c| (c.id, c.calendar.name))
                .collect(),
        }
    }

    // ---------- Import ----------

    fn choose_file(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        let (title, name, suffixes): (_, _, &[&str]) = match self.kind {
            Kind::Contacts => (tr("Import contacts"), tr("Contacts (vCard)"), &["vcf", "vcard"]),
            Kind::Calendar => {
                (tr("Import calendar"), tr("Calendars (iCalendar)"), &["ics", "ical"])
            }
        };
        filter.set_name(Some(name));
        for suffix in suffixes {
            filter.add_suffix(suffix);
        }
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder().title(title).filters(&filters).build();
        let this = self.clone();
        dialog.open(self.window().as_ref(), gio::Cancellable::NONE, move |res| {
            if let Some(path) = res.ok().and_then(|f| f.path()) {
                this.read(path);
            }
        });
    }

    fn read(self: &Rc<Self>, path: PathBuf) {
        let (this, kind) = (self.clone(), self.kind);
        glib::spawn_future_local(async move {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let read = crate::run_bg(async move {
                let data = std::fs::read(&path).map_err(|e| trf!("Could not read: {e}", e = e))?;
                match kind {
                    Kind::Contacts => pim_files::read_contacts(&data).map(Contents::Contacts),
                    Kind::Calendar => pim_files::read_calendar(&data).map(Contents::Calendar),
                }
                .map_err(|e| trf!("Could not import: {e}", e = e))
            });
            match read.await {
                Ok(contents) => this.ask_where(contents, &stem),
                Err(e) => this.toast(&e),
            }
        });
    }

    /// Says what the file holds and asks where to put it.
    fn ask_where(self: &Rc<Self>, contents: Contents, file_name: &str) {
        let mut targets: Vec<(Option<i64>, String)> = Vec::new();
        let (heading, body, new) = match &contents {
            Contents::Contacts(f) => {
                targets.extend(self.collections().into_iter().map(|(id, name)| (Some(id), name)));
                let body = trf!("Contacts in the file: {}.", f.cards.len());
                (tr("Import contacts"), body, None)
            }
            Contents::Calendar(f) => {
                // Those of tasks only do not take events.
                let calendars = self.service.store().calendars().unwrap_or_default();
                targets.extend(
                    calendars
                        .into_iter()
                        .filter(|c| c.events || f.events.is_empty())
                        .map(|c| (Some(c.id), c.calendar.name)),
                );
                let name = f.name.clone().unwrap_or_else(|| file_name.to_string());
                targets.push((None, trf!("New calendar: {name}", name = name)));
                let body =
                    trf!("Events in the file: {}. Tasks: {}.", f.events.len(), f.todos.len());
                (tr("Import calendar"), body, Some(name))
            }
        };
        let names: Vec<String> = targets.iter().map(|(_, name)| name.clone()).collect();
        let (list, row) = picker(self.row_title(), self.icon(), &names);
        let alert = adw::AlertDialog::builder().heading(heading).body(body).build();
        if targets.len() > 1 {
            alert.set_extra_child(Some(&list));
        }
        alert.add_responses(&[("cancel", tr("Cancel")), ("import", tr("Import"))]);
        alert.set_response_appearance("import", adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some("import"));
        alert.set_close_response("cancel");
        let this = self.clone();
        alert.choose(Some(&self.toasts), gio::Cancellable::NONE, move |response| {
            if response != "import" {
                return;
            }
            match targets.get(row.selected() as usize) {
                Some((id, _)) => this.import(contents, *id, new),
                None => this.toast(tr("There is no address book.")),
            }
        });
    }

    /// Without `target`, into a new calendar called `new`.
    fn import(self: &Rc<Self>, contents: Contents, target: Option<i64>, new: Option<String>) {
        let this = self.clone();
        let svc = self.service.clone();
        glib::spawn_future_local(async move {
            let done = crate::run_bg(async move { import(&svc, contents, target, new) }).await;
            this.toast(&done.unwrap_or_else(|e| trf!("Could not import: {e}", e = e)));
            (this.refresh)();
        });
    }

    // ---------- Export ----------

    fn export(self: &Rc<Self>) {
        let collections = self.collections();
        if collections.len() < 2 {
            return self.save(None);
        }
        let all = match self.kind {
            Kind::Contacts => tr("All address books"),
            Kind::Calendar => tr("All calendars"),
        };
        let mut targets = vec![(None, all.to_string())];
        targets.extend(collections.into_iter().map(|(id, name)| (Some(id), name)));
        let names: Vec<String> = targets.iter().map(|(_, name)| name.clone()).collect();
        let (list, row) = picker(self.row_title(), self.icon(), &names);
        let alert = adw::AlertDialog::builder()
            .heading(self.export_title())
            .body(tr("Choose what to save in the file."))
            .extra_child(&list)
            .build();
        alert.add_responses(&[("cancel", tr("Cancel")), ("export", tr("Export"))]);
        alert.set_response_appearance("export", adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some("export"));
        alert.set_close_response("cancel");
        let this = self.clone();
        alert.choose(Some(&self.toasts), gio::Cancellable::NONE, move |response| {
            if response == "export" {
                this.save(targets.get(row.selected() as usize).and_then(|t| t.0));
            }
        });
    }

    fn export_title(&self) -> &'static str {
        match self.kind {
            Kind::Contacts => tr("Export contacts"),
            Kind::Calendar => tr("Export calendar"),
        }
    }

    /// Saves one calendar or address book, or all of them.
    fn save(self: &Rc<Self>, id: Option<i64>) {
        let name = match self.kind {
            Kind::Contacts => "rustlook-contacts.vcf",
            Kind::Calendar => "rustlook-calendar.ics",
        };
        let dialog =
            gtk::FileDialog::builder().title(self.export_title()).initial_name(name).build();
        let this = self.clone();
        dialog.save(self.window().as_ref(), gio::Cancellable::NONE, move |res| {
            let Some(path) = res.ok().and_then(|f| f.path()) else { return };
            let (svc, kind) = (this.service.clone(), this.kind);
            glib::spawn_future_local(async move {
                let saved = crate::run_bg(async move {
                    let text = match kind {
                        Kind::Contacts => svc.export_contacts(id),
                        Kind::Calendar => svc.export_calendar(id),
                    }?;
                    std::fs::write(&path, text)?;
                    Result::Ok(())
                });
                match (saved.await, kind) {
                    (Ok(()), Kind::Contacts) => this.toast(tr("Contacts exported")),
                    (Ok(()), Kind::Calendar) => this.toast(tr("Calendar exported")),
                    (Err(e), _) => this.toast(&trf!("Could not export: {e}", e = e)),
                }
            });
        });
    }
}

/// Returns the text that tells how it went.
fn import(
    svc: &Service,
    contents: Contents,
    target: Option<i64>,
    new: Option<String>,
) -> Result<String> {
    let mut text;
    let (duplicates, failed) = match contents {
        Contents::Contacts(file) => {
            let r = svc.import_contacts(target.unwrap_or_default(), file)?;
            text = trf!("Contacts imported: {}", r.imported);
            (r.duplicates, r.failed)
        }
        Contents::Calendar(file) => {
            let id = match target {
                Some(id) => id,
                None => {
                    let name = new.unwrap_or_default();
                    svc.store().add_calendar(&NewCalendar { name, ..Default::default() })?.id
                }
            };
            let r = svc.import_calendar(id, file)?;
            text = trf!("Events imported: {}. Tasks: {}", r.events, r.tasks);
            if r.exceptions > 0 {
                text += &trf!(". Changes to single days left out: {}", r.exceptions);
            }
            (r.duplicates, r.failed)
        }
    };
    if duplicates > 0 {
        text += &trf!(". Already there: {}", duplicates);
    }
    if failed > 0 {
        text += &trf!(". Could not be imported: {}", failed);
    }
    Ok(text)
}
