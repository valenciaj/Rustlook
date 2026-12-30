// SPDX-License-Identifier: GPL-3.0-or-later
//! Same settings, rules, templates... on all the user's devices: Preferences → Devices and the
//! sync in the background.

use crate::icons::RowIcon;
use crate::prefs_dialog::PrefsDialog;
use crate::run_bg;
use adw::prelude::*;
use chrono::{DateTime, Local, Utc};
use gtk::glib;
use rustlook_core::config::{Config, DeviceSyncConfig, SyncPlace};
use rustlook_i18n::{tr, trc, trf};
use rustlook_service::device_sync::{DeviceSyncReport, Start, SyncedDevice};
use rustlook_service::{Error, Service};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// Seconds between checks for changes made here, which are sent without waiting.
const TICK_SECONDS: u32 = 60;
/// Seconds after starting for the first sync.
const FIRST_SECONDS: u32 = 5;

type Refresh = (glib::WeakRef<gtk::Widget>, Rc<dyn Fn()>);

thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(false) };
    static LAST_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
    static VIEWS: RefCell<Vec<Refresh>> = const { RefCell::new(Vec::new()) };
}

/// `refresh` is called when something arrives from another device, if `view` is on screen.
pub fn on_change(view: &impl IsA<gtk::Widget>, refresh: impl Fn() + 'static) {
    let view = view.as_ref().downgrade();
    VIEWS.with_borrow_mut(|v| v.push((view, Rc::new(refresh))));
}

/// Shows what has arrived, without restarting.
fn show_changes(service: &Service) {
    let c = service.settings();
    crate::appearance::apply(&c.appearance);
    crate::shortcuts::apply(&c.keyboard);
    crate::labels::refresh_mail();
    crate::mail_view::refresh_layout();
    crate::calendar_view::refresh_open();
    let mut open = Vec::new();
    VIEWS.with_borrow_mut(|v| {
        v.retain(|(w, _)| w.upgrade().is_some());
        open.extend(v.iter().filter_map(|(w, f)| w.upgrade().map(|w| (w, f.clone()))));
    });
    for (_, refresh) in open.iter().filter(|(w, _)| w.is_mapped()) {
        refresh();
    }
}

async fn run(service: &Arc<Service>) -> Result<DeviceSyncReport, String> {
    RUNNING.set(true);
    let svc = service.clone();
    let r = run_bg(async move { svc.sync_devices().await }).await;
    RUNNING.set(false);
    if r.as_ref().is_ok_and(|r| r.changed > 0) {
        show_changes(service);
    }
    let r = r.map_err(|e| e.to_string());
    LAST_ERROR.with_borrow_mut(|e| *e = r.as_ref().err().cloned());
    r
}

/// Soon after starting, a minute after each change made here and every `device_sync.minutes`.
pub fn start_auto(service: &Arc<Service>) {
    let every =
        |svc: &Service| Some(svc.settings().device_sync).filter(|c| c.enabled && c.minutes > 0);
    let sync = |svc: Arc<Service>, only_if_pending: bool| {
        if RUNNING.get() {
            return;
        }
        glib::spawn_future_local(async move {
            if only_if_pending {
                let s = svc.clone();
                let pending = run_bg(async move { s.device_changes_pending() }).await;
                if !pending.unwrap_or(false) || RUNNING.get() {
                    return;
                }
            }
            if let Err(e) = run(&svc).await {
                tracing::warn!(error = e, "could not sync the devices");
            }
        });
    };
    let svc = service.clone();
    glib::timeout_add_seconds_local_once(FIRST_SECONDS, move || {
        if every(&svc).is_some() {
            sync(svc, false);
        }
    });
    let svc = service.clone();
    let minutes = Cell::new(0);
    glib::timeout_add_seconds_local(TICK_SECONDS, move || {
        if let Some(c) = every(&svc) {
            minutes.set(minutes.get() + 1);
            let due = minutes.get() >= c.minutes;
            if due {
                minutes.set(0);
            }
            sync(svc.clone(), !due);
        }
        glib::ControlFlow::Continue
    });
}

/// Name for this device until the user gives it another one.
fn default_name() -> String {
    let name = glib::host_name().to_string();
    name.split('.').next().unwrap_or_default().to_string()
}

fn when(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%d/%m/%Y %H:%M").to_string()
}

/// Preferences → Devices.
struct Page {
    service: Arc<Service>,
    dialog: PrefsDialog,
    page: adw::PreferencesPage,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
}

pub fn page(dialog: &PrefsDialog, service: &Arc<Service>) {
    let page = adw::PreferencesPage::builder()
        .title(tr("Devices"))
        .name("devices")
        .icon_name("computer-symbolic")
        .build();
    dialog.add(&page);
    let p = Rc::new(Page {
        service: service.clone(),
        dialog: dialog.clone(),
        page,
        groups: RefCell::default(),
    });
    p.fill();
}

fn text_button(label: &str) -> gtk::Button {
    gtk::Button::builder().label(label).valign(gtk::Align::Center).build()
}

impl Page {
    fn toast(&self, text: &str) {
        let toast = adw::Toast::builder().title(text).use_markup(false).timeout(8).build();
        self.dialog.add_toast(toast);
    }

    fn group(&self, title: &str, description: &str) -> adw::PreferencesGroup {
        let g = adw::PreferencesGroup::builder().title(title).description(description).build();
        self.page.add(&g);
        self.groups.borrow_mut().push(g.clone());
        g
    }

    /// Changes these settings right away: they do not wait for Preferences to be closed.
    fn change(&self, f: impl Fn(&mut DeviceSyncConfig)) {
        let r = self.service.change_settings(|c| {
            let mut c: Config = c.clone();
            f(&mut c.device_sync);
            Ok(c)
        });
        if let Err(e) = r {
            self.toast(&trf!("Could not save the configuration: {e}", e = e));
        }
    }

    fn fill(self: &Rc<Self>) {
        for g in self.groups.take() {
            self.page.remove(&g);
        }
        if self.service.settings().device_sync.enabled {
            self.fill_on();
        } else {
            self.fill_off();
        }
    }

    // ---- Not syncing yet ----

    fn fill_off(self: &Rc<Self>) {
        let c = self.service.settings().device_sync;
        let place = self.group(
            tr("Sync between your devices"),
            tr("The same settings, signatures, templates, rules, labels, tasks… on all your \
                computers. Everything is encrypted before leaving this one. Passwords never leave \
                it."),
        );
        let name = adw::EntryRow::builder()
            .title(tr("Name of this device"))
            .text(if c.device_name.is_empty() { default_name() } else { c.device_name })
            .build()
            .with_icon("computer-symbolic");
        let kinds =
            [tr("A folder of your mail"), tr("A folder on this computer"), tr("Your S3 storage")];
        let kind = adw::ComboRow::builder()
            .title(tr("Where to leave the data"))
            .model(&gtk::StringList::new(&kinds))
            .selected(match c.place {
                SyncPlace::Mail => 0,
                SyncPlace::Folder => 1,
                SyncPlace::S3 => 2,
            })
            .build()
            .with_icon("folder-remote-symbolic");
        let emails: Vec<String> = self
            .service
            .store()
            .accounts()
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.email)
            .collect();
        let names: Vec<&str> = emails.iter().map(String::as_str).collect();
        let account = adw::ComboRow::builder()
            .title(tr("Account"))
            .subtitle(tr("The same one on all the devices"))
            .model(&gtk::StringList::new(&names))
            .build()
            .with_icon("mail-unread-symbolic");
        if let Some(i) = emails.iter().position(|e| *e == c.account) {
            account.set_selected(i as u32);
        }
        let folder = adw::ActionRow::builder()
            .title(tr("Folder"))
            .use_markup(false)
            .build()
            .with_icon("folder-symbolic");
        let path = Rc::new(RefCell::new(c.folder));
        let show_path = {
            let (folder, path) = (folder.clone(), path.clone());
            move || {
                let path = path.borrow();
                folder.set_subtitle(if path.is_empty() {
                    tr("One that Nextcloud, Dropbox, Syncthing… copies to your devices")
                } else {
                    &path
                });
            }
        };
        show_path();
        let choose = text_button(tr("Choose…"));
        folder.add_suffix(&choose);
        choose.connect_clicked(move |b| {
            let root = b.root().and_downcast::<gtk::Window>();
            let (path, show_path) = (path.clone(), show_path.clone());
            let picker = gtk::FileDialog::builder().title(tr("Folder")).build();
            picker.select_folder(root.as_ref(), gtk::gio::Cancellable::NONE, move |r| {
                if let Some(p) = r.ok().and_then(|f| f.path()) {
                    path.replace(p.to_string_lossy().into_owned());
                    show_path();
                }
            });
        });
        let s3 = adw::ActionRow::builder()
            .title(tr("The bucket in Preferences → Storage"))
            .subtitle(tr("It must be set up on all the devices"))
            .build()
            .with_icon("dialog-information-symbolic");
        place.add(&name);
        place.add(&kind);
        place.add(&account);
        place.add(&folder);
        place.add(&s3);
        let update = {
            let (account, folder, s3) = (account.clone(), folder.clone(), s3.clone());
            move |kind: &adw::ComboRow| {
                account.set_visible(kind.selected() == 0);
                folder.set_visible(kind.selected() == 1);
                s3.set_visible(kind.selected() == 2);
            }
        };
        update(&kind);
        kind.connect_selected_notify(update);

        let conf = {
            let (page, folder) = (self.clone(), folder.clone());
            move || {
                let c = page.service.settings().device_sync;
                let typed = name.text().trim().to_string();
                let path = folder.subtitle().filter(|p| std::path::Path::new(p).is_absolute());
                DeviceSyncConfig {
                    device_name: if typed.is_empty() { default_name() } else { typed },
                    place: match kind.selected() {
                        0 => SyncPlace::Mail,
                        1 => SyncPlace::Folder,
                        _ => SyncPlace::S3,
                    },
                    account: emails.get(account.selected() as usize).cloned().unwrap_or_default(),
                    folder: path.map(String::from).unwrap_or_default(),
                    ..c
                }
            }
        };
        let first = self
            .group(tr("Is it the first device?"), tr("You will get a code for the other ones."));
        let start = adw::ActionRow::builder()
            .title(tr("Start here"))
            .subtitle(tr("What this device has is what the others will get"))
            .build()
            .with_icon("media-playback-start-symbolic");
        let button = text_button(trc("syncing", "Start"));
        button.add_css_class("suggested-action");
        start.add_suffix(&button);
        first.add(&start);
        let join = self.group(
            tr("Do you already have it on another device?"),
            tr("Copy the code from Preferences → Devices on that one. If something differs, what \
                the others have wins; what only this device has is added."),
        );
        let code = adw::EntryRow::builder()
            .title(tr("Code from the other device"))
            .show_apply_button(true)
            .build()
            .with_icon("dialog-password-symbolic");
        join.add(&code);

        let conf = Rc::new(conf);
        let (page, c) = (self.clone(), conf.clone());
        button.connect_clicked(move |b| {
            page.clone().begin(c(), Start::First { replace: false }, b.upcast_ref());
        });
        let page = self.clone();
        code.connect_apply(move |row| {
            let start = Start::Join(row.text().to_string());
            page.clone().begin(conf(), start, row.upcast_ref());
        });
    }

    /// `from` is disabled meanwhile.
    fn begin(self: Rc<Self>, conf: DeviceSyncConfig, start: Start, from: &gtk::Widget) {
        from.set_sensitive(false);
        let from = from.clone();
        glib::spawn_future_local(async move {
            let (svc, c) = (self.service.clone(), conf.clone());
            let r = run_bg(async move { svc.start_device_sync(&c, start).await }).await;
            from.set_sensitive(true);
            match r {
                Ok(_) => {
                    let r = run(&self.service).await;
                    self.fill();
                    self.show_result(r);
                }
                Err(Error::SyncInUse) => self.ask_to_replace(conf, &from),
                Err(e) => self.toast(&trf!("Could not start: {e}", e = e)),
            }
        });
    }

    fn ask_to_replace(self: &Rc<Self>, conf: DeviceSyncConfig, from: &gtk::Widget) {
        let alert = adw::AlertDialog::new(
            Some(tr("Other devices already sync there")),
            Some(tr(
                "To join them, copy the code from one of them. If you no longer have any of them, \
                 you can start again: what they left there is deleted.",
            )),
        );
        alert.add_responses(&[("cancel", tr("Cancel")), ("replace", tr("Start again"))]);
        alert.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        let (page, from) = (self.clone(), from.clone());
        alert.connect_response(Some("replace"), move |_, _| {
            page.clone().begin(conf.clone(), Start::First { replace: true }, &from);
        });
        alert.present(Some(&self.dialog));
    }

    fn show_result(&self, r: Result<DeviceSyncReport, String>) {
        let text = match r {
            Ok(DeviceSyncReport { needs_update: true, .. }) => {
                tr("Another device has a newer Rustlook: update this one to read its changes")
                    .into()
            }
            Ok(r) if r.changed > 0 => trf!("Synced. Changes here: {n}", n = r.changed),
            Ok(_) => tr("Everything is up to date").to_string(),
            Err(e) => trf!("Could not sync: {e}", e = e),
        };
        self.toast(&text);
    }

    // ---- Syncing ----

    fn fill_on(self: &Rc<Self>) {
        let c = self.service.settings().device_sync;
        let status = self.service.device_sync_status().unwrap_or_default();
        let main = self.group(
            tr("Sync between your devices"),
            tr("On the other device, open Preferences → Devices and enter this code there. \
                Whoever has it can read what is synced: do not share it."),
        );
        main.add(&self.code_row());
        let last = status.last_sync.map(when).unwrap_or_else(|| tr("never").into());
        let last = trf!("Last time: {date}", date = last);
        let error = LAST_ERROR.with_borrow(|e| e.clone());
        let place = match c.place {
            SyncPlace::Mail => c.account.clone(),
            SyncPlace::Folder => c.folder.clone(),
            SyncPlace::S3 => "S3".into(),
        };
        let sync = adw::ActionRow::builder()
            .use_markup(false)
            .title(tr("Sync now"))
            .subtitle(match error {
                Some(e) => trf!("Could not sync: {e}", e = e),
                None => format!("{last} · {place}"),
            })
            .build()
            .with_icon("view-refresh-symbolic");
        let button = text_button(tr("Sync"));
        sync.add_suffix(&button);
        main.add(&sync);
        let page = self.clone();
        button.connect_clicked(move |b| {
            b.set_sensitive(false);
            let page = page.clone();
            glib::spawn_future_local(async move {
                let r = run(&page.service).await;
                page.fill();
                page.show_result(r);
            });
        });
        let minutes = adw::SpinRow::with_range(0.0, 24.0 * 60.0, 1.0)
            .with_icon("document-open-recent-symbolic");
        minutes.set_title(tr("Look for changes every (minutes)"));
        minutes.set_subtitle(tr("0: only by hand"));
        minutes.set_value(c.minutes.into());
        main.add(&minutes);
        let page = self.clone();
        minutes.connect_value_notify(move |s| {
            let n = s.value() as u32;
            page.change(|c| c.minutes = n);
        });

        let what = self.group(
            tr("What to sync"),
            tr("Scheduled messages and the automatic reply stay on each device, so that nothing \
                is sent twice."),
        );
        type Part =
            (&'static str, &'static str, &'static str, bool, fn(&mut DeviceSyncConfig, bool));
        let parts: [Part; 7] = [
            (
                tr("Settings"),
                tr("Look, shortcuts, notifications, spelling words… Not the API nor the storage"),
                "emblem-system-symbolic",
                c.settings,
                |c, on| c.settings = on,
            ),
            (
                tr("Mail"),
                tr(
                    "Signatures, aliases, templates, text blocks, rules, notification rules, labels, \
                    virtual folders and snoozed messages",
                ),
                "mail-unread-symbolic",
                c.mail,
                |c, on| c.mail = on,
            ),
            (
                tr("Calendars and tasks"),
                tr("Those that are only on this computer"),
                "x-office-calendar-symbolic",
                c.calendar,
                |c, on| c.calendar = on,
            ),
            (
                tr("Contacts"),
                tr("Those that are only on this computer"),
                "x-office-address-book-symbolic",
                c.contacts,
                |c, on| c.contacts = on,
            ),
            (
                tr("Notes"),
                tr("With their groups"),
                "accessories-text-editor-symbolic",
                c.notes,
                |c, on| c.notes = on,
            ),
            (
                tr("News"),
                tr("Subscriptions, but not what you have read"),
                "application-rss+xml-symbolic",
                c.news,
                |c, on| c.news = on,
            ),
            (
                tr("Junk mail filter"),
                tr("What it has learned"),
                "mail-mark-junk-symbolic",
                c.junk,
                |c, on| c.junk = on,
            ),
        ];
        for (title, subtitle, icon, active, set) in parts {
            let row = adw::SwitchRow::builder()
                .title(title)
                .subtitle(subtitle)
                .active(active)
                .build()
                .with_icon(icon);
            what.add(&row);
            let page = self.clone();
            row.connect_active_notify(move |r| {
                let on = r.is_active();
                page.change(|c| set(c, on));
            });
        }

        let devices = self.group(tr("Devices"), "");
        for d in &status.devices {
            devices.add(&self.device_row(d));
        }
        let stop = adw::ActionRow::builder()
            .title(tr("Stop syncing"))
            .subtitle(tr("Nothing is deleted from this device"))
            .build()
            .with_icon("process-stop-symbolic");
        let button = text_button(tr("Stop…"));
        button.add_css_class("destructive-action");
        stop.add_suffix(&button);
        self.group("", "").add(&stop);
        let page = self.clone();
        button.connect_clicked(move |_| page.ask_to_stop());
    }

    fn code_row(self: &Rc<Self>) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(tr("Code for the other devices"))
            .subtitle("•••• •••• ••••")
            .subtitle_selectable(true)
            .build()
            .with_icon("dialog-password-symbolic");
        let show = text_button(tr("Show"));
        let copy = text_button(tr("Copy"));
        row.add_suffix(&show);
        row.add_suffix(&copy);
        let with_code = |page: &Rc<Self>, f: Rc<dyn Fn(&str)>| {
            let page = page.clone();
            move |_: &gtk::Button| {
                let (svc, page, f) = (page.service.clone(), page.clone(), f.clone());
                glib::spawn_future_local(async move {
                    match run_bg(async move { svc.device_sync_code().await }).await {
                        Ok(Some(code)) => f(&code),
                        Ok(None) => page.toast(tr("The code is no longer in the keyring")),
                        Err(e) => page.toast(&e.to_string()),
                    }
                });
            }
        };
        let shown = row.clone();
        show.connect_clicked(with_code(self, Rc::new(move |code| shown.set_subtitle(code))));
        let page = Rc::downgrade(self);
        copy.connect_clicked(with_code(
            self,
            Rc::new(move |code| {
                if let Some(page) = page.upgrade() {
                    page.dialog.clipboard().set_text(code);
                    page.toast(tr("Code copied"));
                }
            }),
        ));
        row
    }

    fn device_row(self: &Rc<Self>, d: &SyncedDevice) -> adw::ActionRow {
        let changed = trf!("Last change: {date}", date = when(d.last_change));
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&d.name)
            .subtitle(if d.this_device {
                format!("{} · {changed}", tr("This device"))
            } else {
                changed
            })
            .build()
            .with_icon("computer-symbolic");
        if d.this_device {
            return row;
        }
        let forget = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Remove from the list (if it is still in use, it comes back)"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        row.add_suffix(&forget);
        let (page, id) = (self.clone(), d.id.clone());
        forget.connect_clicked(move |b| {
            b.set_sensitive(false);
            let (page, id) = (page.clone(), id.clone());
            glib::spawn_future_local(async move {
                let svc = page.service.clone();
                let r = run_bg(async move { svc.forget_device(&id).await }).await;
                page.fill();
                if let Err(e) = r {
                    page.toast(&trf!("Could not sync: {e}", e = e));
                }
            });
        });
        row
    }

    fn ask_to_stop(self: &Rc<Self>) {
        let alert = adw::AlertDialog::new(
            Some(tr("Stop syncing?")),
            Some(tr(
                "Everything stays on this device. If you have lost one of your devices, stop on \
                 all of them and start again: the new code leaves it out.",
            )),
        );
        alert.add_responses(&[
            ("cancel", tr("Cancel")),
            ("this", tr("Only here")),
            ("all", tr("Here, and delete everything stored")),
        ]);
        alert.set_response_appearance("all", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        let page = self.clone();
        alert.connect_response(None, move |_, r| {
            let all = match r {
                "this" => false,
                "all" => true,
                _ => return,
            };
            let page = page.clone();
            glib::spawn_future_local(async move {
                let svc = page.service.clone();
                let r = run_bg(async move { svc.stop_device_sync(all).await }).await;
                LAST_ERROR.take();
                page.fill();
                page.toast(&match r {
                    Ok(true) => tr("This device no longer syncs").to_string(),
                    Ok(false) => {
                        tr("This device no longer syncs, but what it had left there could not be \
                            deleted")
                        .to_string()
                    }
                    Err(e) => trf!("Could not stop: {e}", e = e),
                });
            });
        });
        alert.present(Some(&self.dialog));
    }
}
