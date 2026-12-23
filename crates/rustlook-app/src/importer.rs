// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → Import: bring mail from Thunderbird (profiles, mbox), Maildir folders and
//! Outlook PST files into an account.

use crate::icons::RowIcon;
use crate::run_bg;
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_core::config::Config;
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use rustlook_service::import::{ImportProgress, SourceKind};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Name of the page, to open it from the main menu.
pub const PAGE_NAME: &str = "import";

/// Settings in Preferences → Import.
#[derive(Clone)]
pub struct Prefs {
    root: adw::EntryRow,
    skip_duplicates: adw::SwitchRow,
    keep_flags: adw::SwitchRow,
    skip_deleted: adw::SwitchRow,
    readpst: adw::EntryRow,
}

impl Prefs {
    pub fn apply(&self, c: &mut Config) {
        c.import.root_folder = self.root.text().trim().to_string();
        c.import.skip_duplicates = self.skip_duplicates.is_active();
        c.import.keep_flags = self.keep_flags.is_active();
        c.import.skip_deleted = self.skip_deleted.is_active();
        c.import.readpst = self.readpst.text().trim().to_string();
    }
}

/// Is the PST converter installed?
fn readpst_available(cmd: &str) -> bool {
    std::process::Command::new(cmd)
        .arg("-V")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
}

fn kind_name(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Mbox => "mbox",
        SourceKind::Thunderbird => tr("Thunderbird profile"),
        SourceKind::Pst => tr("Outlook PST"),
    }
}

pub fn page(dialog: &adw::PreferencesDialog, service: &Arc<Service>, c: &Config) -> Prefs {
    let page = adw::PreferencesPage::builder()
        .name(PAGE_NAME)
        .title(tr("Import"))
        .icon_name("document-open-symbolic")
        .build();
    dialog.add(&page);
    let i = &c.import;
    let switch = |title: &str, subtitle: &str, on: bool| {
        adw::SwitchRow::builder().title(title).subtitle(subtitle).active(on).build()
    };
    let prefs = Prefs {
        root: adw::EntryRow::builder()
            .title(tr("Folder to import into (empty: the account's root)"))
            .text(&i.root_folder)
            .build()
            .with_icon("folder-symbolic"),
        skip_duplicates: switch(
            tr("Skip messages already there"),
            tr("Same Message-ID in the account: importing again creates no duplicates"),
            i.skip_duplicates,
        )
        .with_icon("edit-copy-symbolic"),
        keep_flags: switch(
            tr("Keep read, starred and labels"),
            tr("Also answered and Thunderbird's coloured labels"),
            i.keep_flags,
        )
        .with_icon("starred-symbolic"),
        skip_deleted: switch(
            tr("Skip deleted messages not yet compacted"),
            tr("Thunderbird keeps deleted messages until the folder is compacted"),
            i.skip_deleted,
        )
        .with_icon("user-trash-symbolic"),
        readpst: adw::EntryRow::builder()
            .title(tr("PST converter (readpst, pst-utils package)"))
            .text(&i.readpst)
            .build()
            .with_icon("system-run-symbolic"),
    };

    // ---------- Sources ----------
    let sources = adw::PreferencesGroup::builder()
        .title(tr("Import mail"))
        .description(tr(
            "Messages are uploaded to the account you choose, with their folders: they end up \
                on the server and on your other computers. Close Thunderbird before importing \
                its profile.",
        ))
        .build();
    let start = {
        let (dialog, service, prefs) = (dialog.clone(), service.clone(), prefs.clone());
        Rc::new(move |kind: SourceKind, path: PathBuf| {
            // Whatever is on this page already applies to this import.
            let mut c = service.settings();
            prefs.apply(&mut c);
            service.set_settings(&c);
            wizard(&dialog, &service, kind, path);
        })
    };
    let button =
        |label: &str| gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
    for p in service.thunderbird_profiles() {
        let row = adw::ActionRow::builder()
            .title(format!("Thunderbird: {}", p.name))
            .subtitle(p.path.display().to_string())
            .build()
            .with_icon("mail-read-symbolic");
        if p.default {
            row.set_title(&trf!("Thunderbird: {} (default)", p.name));
        }
        let b = button(tr("Import…"));
        let (start, path) = (start.clone(), p.path.clone());
        b.connect_clicked(move |_| start(SourceKind::Thunderbird, path.clone()));
        row.add_suffix(&b);
        sources.add(&row);
    }
    let pick =
        |title: &str, subtitle: &str, kind: SourceKind, folder: bool, filter: Option<&str>| {
            let icon = match kind {
                SourceKind::Thunderbird => "mail-read-symbolic",
                SourceKind::Pst => "package-x-generic-symbolic",
                SourceKind::Mbox if folder => "folder-symbolic",
                SourceKind::Mbox => "text-x-generic-symbolic",
            };
            let row =
                adw::ActionRow::builder().title(title).subtitle(subtitle).build().with_icon(icon);
            let b = button(if folder { tr("Choose folder…") } else { tr("Choose file…") });
            let start = start.clone();
            let filter = filter.map(str::to_string);
            let picker_title = title.to_string();
            b.connect_clicked(move |b| {
                let fd = gtk::FileDialog::builder().title(picker_title.as_str()).build();
                if let Some(pattern) = &filter {
                    let f = gtk::FileFilter::new();
                    for p in pattern.split(';') {
                        f.add_pattern(p);
                    }
                    f.set_name(Some(pattern));
                    let list = gio::ListStore::new::<gtk::FileFilter>();
                    list.append(&f);
                    fd.set_filters(Some(&list));
                }
                let root = b.root().and_then(|r| r.downcast::<gtk::Window>().ok());
                let start = start.clone();
                let done = move |res: Result<gio::File, glib::Error>| {
                    if let Some(path) = res.ok().and_then(|f| f.path()) {
                        start(kind, path);
                    }
                };
                if folder {
                    fd.select_folder(root.as_ref(), gio::Cancellable::NONE, done);
                } else {
                    fd.open(root.as_ref(), gio::Cancellable::NONE, done);
                }
            });
            row.add_suffix(&b);
            row
        };
    sources.add(&pick(
        tr("Another Thunderbird profile"),
        tr("The profile folder (the one with Mail/ and ImapMail/)"),
        SourceKind::Thunderbird,
        true,
        None,
    ));
    sources.add(&pick(
        tr("Mbox file"),
        "Thunderbird, Evolution, mutt, Google Takeout…",
        SourceKind::Mbox,
        false,
        None,
    ));
    sources.add(&pick(
        tr("Folder with mbox or Maildir"),
        tr("Imports everything inside, with its subfolders"),
        SourceKind::Mbox,
        true,
        None,
    ));
    let pst_subtitle = if readpst_available(&i.readpst) {
        tr("Outlook for Windows: .pst or .ost file")
    } else {
        tr("readpst is needed: sudo apt install pst-utils")
    };
    sources.add(&pick(
        tr("Outlook PST file"),
        pst_subtitle,
        SourceKind::Pst,
        false,
        Some("*.pst;*.PST;*.ost;*.OST"),
    ));
    page.add(&sources);

    // ---------- Settings ----------
    let settings = adw::PreferencesGroup::builder().title(tr("Settings")).build();
    settings.add(&prefs.root);
    settings.add(&prefs.skip_duplicates);
    settings.add(&prefs.keep_flags);
    settings.add(&prefs.skip_deleted);
    settings.add(&prefs.readpst);
    page.add(&settings);
    prefs
}

/// Import dialog: destination account, folders and progress.
fn wizard(
    parent: &adw::PreferencesDialog,
    service: &Arc<Service>,
    kind: SourceKind,
    path: PathBuf,
) {
    let accounts = service.store().accounts().unwrap_or_default();
    if accounts.is_empty() {
        parent.add_toast(adw::Toast::new(tr("Add an account first (Accounts)")));
        return;
    }
    let dialog = adw::Dialog::builder()
        .title(tr("Import mail"))
        .content_width(560)
        .content_height(520)
        .build();
    let header = adw::HeaderBar::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(12)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    let source = adw::PreferencesGroup::builder()
        .title(trf!("Source: {}", kind_name(kind)))
        .description(path.display().to_string())
        .build();
    let names: Vec<String> =
        accounts.iter().map(|a| format!("{} <{}>", a.display_name, a.email)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let account = adw::ComboRow::builder()
        .title(tr("Destination account"))
        .model(&gtk::StringList::new(&names))
        .build()
        .with_icon("avatar-default-symbolic");
    source.add(&account);
    content.append(&source);
    // Progress and result on top, so they are visible without scrolling.
    let progress = gtk::ProgressBar::builder().show_text(true).visible(false).build();
    content.append(&progress);
    let result = gtk::Label::builder().wrap(true).xalign(0.0).visible(false).build();
    content.append(&result);

    let folders = gtk::ListBox::builder().css_classes(["boxed-list"]).build();
    folders.set_selection_mode(gtk::SelectionMode::None);
    let folders_title =
        gtk::Label::builder().label(tr("Folders")).xalign(0.0).css_classes(["heading"]).build();
    content.append(&folders_title);
    content.append(&folders);

    let scroll = gtk::ScrolledWindow::builder()
        .child(&content)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    view.set_content(Some(&scroll));

    let go = gtk::Button::builder().label(tr("Import")).css_classes(["suggested-action"]).build();
    let bottom = gtk::Box::builder()
        .halign(gtk::Align::End)
        .margin_top(6)
        .margin_bottom(12)
        .margin_end(18)
        .build();
    bottom.append(&go);
    view.add_bottom_bar(&bottom);
    dialog.set_child(Some(&view));

    // Folders that will be created (a PST would have to be converted twice: skipped).
    let root = service.settings().import.root_folder;
    if kind == SourceKind::Pst {
        let where_ = if root.is_empty() {
            tr("the account's root").into()
        } else {
            trf!("“{root}”", root = root)
        };
        folders.append(
            &adw::ActionRow::builder()
                .title(trf!("Those in the PST, under {where_}", where_ = where_))
                .build()
                .with_icon("folder-symbolic"),
        );
    } else {
        let spinner = adw::ActionRow::builder()
            .title(tr("Looking for folders…"))
            .build()
            .with_icon("content-loading-symbolic");
        folders.append(&spinner);
        let (svc, folders, go, path) = (service.clone(), folders.clone(), go.clone(), path.clone());
        glib::spawn_future_local(async move {
            let r = run_bg(async move { svc.import_plan(kind, &path).await }).await;
            folders.remove_all();
            match r {
                Ok(plan) if plan.is_empty() => {
                    folders.append(
                        &adw::ActionRow::builder()
                            .title(tr("There is no mail here"))
                            .build()
                            .with_icon("dialog-information-symbolic"),
                    );
                    go.set_sensitive(false);
                }
                Ok(plan) => {
                    for p in plan {
                        let row = adw::ActionRow::builder()
                            .title(glib::markup_escape_text(&p.source))
                            .subtitle(glib::markup_escape_text(&format!("→ {}", p.target)))
                            .build()
                            .with_icon("folder-symbolic");
                        folders.append(&row);
                    }
                }
                Err(e) => {
                    let row = adw::ActionRow::builder()
                        .title(tr("Cannot import"))
                        .subtitle(glib::markup_escape_text(&e.to_string()))
                        .build()
                        .with_icon("dialog-error-symbolic");
                    folders.append(&row);
                    go.set_sensitive(false);
                }
            }
        });
    }

    let running = Rc::new(RefCell::new(false));
    {
        let running = running.clone();
        dialog.connect_close_attempt(move |d| {
            if !*running.borrow() {
                d.force_close();
            }
        });
        dialog.set_can_close(false);
    }
    {
        let (svc, dialog, parent) = (service.clone(), dialog.clone(), parent.clone());
        go.connect_clicked(move |go| {
            if go.label().as_deref() == Some(tr("Close")) {
                dialog.force_close();
                return;
            }
            let Some(acc) = accounts.get(account.selected() as usize) else { return };
            let account_id = acc.id;
            *running.borrow_mut() = true;
            go.set_sensitive(false);
            account.set_sensitive(false);
            progress.set_visible(true);
            progress.set_text(Some(if kind == SourceKind::Pst {
                tr("Converting the PST…")
            } else {
                tr("Starting…")
            }));
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ImportProgress>();
            {
                let progress = progress.clone();
                glib::spawn_future_local(async move {
                    while let Some(p) = rx.recv().await {
                        if p.folder.is_empty() {
                            progress.set_fraction(1.0);
                            progress
                                .set_text(Some(&trf!("Syncing… ({} messages read)", p.messages)));
                            continue;
                        }
                        progress.set_fraction(
                            (p.folder_index.saturating_sub(1)) as f64
                                / p.folder_count.max(1) as f64,
                        );
                        progress.set_text(Some(&trf!(
                            "Folder {} of {}: {} · {} messages",
                            p.folder_index,
                            p.folder_count,
                            p.folder,
                            p.messages
                        )));
                    }
                });
            }
            let (svc, path) = (svc.clone(), path.clone());
            let (go, progress, result, running, parent) =
                (go.clone(), progress.clone(), result.clone(), running.clone(), parent.clone());
            glib::spawn_future_local(async move {
                let r = run_bg(async move {
                    let send = move |p: ImportProgress| {
                        let _ = tx.send(p);
                    };
                    svc.import_mail(account_id, kind, &path, &send).await
                })
                .await;
                *running.borrow_mut() = false;
                progress.set_visible(false);
                result.set_visible(true);
                match r {
                    Ok(rep) => {
                        let mut text = trf!(
                            "Imported {} messages into {} folders.",
                            rep.imported,
                            rep.folders
                        );
                        if rep.duplicates > 0 {
                            text.push_str(&trf!(" {} were already there.", rep.duplicates));
                        }
                        if rep.deleted > 0 {
                            text.push_str(&trf!(" {} deleted ones not imported.", rep.deleted));
                        }
                        if rep.failed > 0 {
                            text.push_str(&trf!(" {} could not be uploaded.", rep.failed));
                        }
                        for f in &rep.skipped_folders {
                            text.push_str(&trf!("\nIncomplete folder: {f}", f = f));
                        }
                        if !rep.skipped_folders.is_empty() {
                            result.add_css_class("warning");
                        }
                        result.set_label(&text);
                        parent.add_toast(adw::Toast::new(&trf!(
                            "Imported {} messages",
                            rep.imported
                        )));
                        crate::labels::refresh_mail();
                    }
                    Err(e) => {
                        result.set_label(&trf!("Could not import: {e}", e = e));
                        result.add_css_class("error");
                    }
                }
                go.set_label(tr("Close"));
                go.remove_css_class("suggested-action");
                go.set_sensitive(true);
            });
        });
    }
    dialog.present(Some(parent));
}
