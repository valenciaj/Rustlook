// SPDX-License-Identifier: GPL-3.0-or-later
//! Making and restoring backups: the dialogs, the restart and the automatic ones.

use crate::attachments::human_size;
use crate::{background, run_bg};
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_i18n::{tr, trf};
use rustlook_service::{Service, backup};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const NOTICE_ID: &str = "backup";
/// Minutes between checks of whether a backup is due.
const CHECK_MINUTES: u32 = 10;

/// Rustlook has to open again when it ends.
static RESTART: AtomicBool = AtomicBool::new(false);

pub fn date(d: chrono::DateTime<chrono::Utc>) -> String {
    d.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string()
}

fn window_of(parent: &impl IsA<gtk::Widget>) -> Option<gtk::Window> {
    parent.root().and_downcast()
}

fn show_error(parent: &impl IsA<gtk::Widget>, title: &str, error: &str) {
    let alert = adw::AlertDialog::new(Some(title), Some(error));
    alert.add_response("close", tr("Close"));
    alert.present(Some(parent));
}

/// Dialog that cannot be closed while something long is being done.
fn busy(parent: &impl IsA<gtk::Widget>, text: &str) -> adw::Dialog {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(36)
        .margin_bottom(36)
        .margin_start(36)
        .margin_end(36)
        .build();
    let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32);
    content.append(&spinner.build());
    content.append(
        &gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center).build(),
    );
    let dialog = adw::Dialog::builder().child(&content).can_close(false).build();
    dialog.present(Some(parent));
    dialog
}

fn password_row(title: &str) -> adw::PasswordEntryRow {
    adw::PasswordEntryRow::builder().title(title).activates_default(true).build()
}

fn boxed(rows: &[&adw::PasswordEntryRow]) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    for r in rows {
        list.append(*r);
    }
    list
}

/// Asks for a new password, twice. `None` if cancelled.
pub async fn ask_new_password(parent: &impl IsA<gtk::Widget>) -> Option<String> {
    let (first, second) = (password_row(tr("Password")), password_row(tr("Repeat the password")));
    let alert = adw::AlertDialog::new(
        Some(tr("Password for the backup")),
        Some(&trf!(
            "It will be needed to restore it, here or on another computer. Keep it somewhere \
             safe: without it, nobody can open the backup. At least {n} characters.",
            n = backup::MIN_PASSWORD
        )),
    );
    alert.set_extra_child(Some(&boxed(&[&first, &second])));
    alert.add_responses(&[("cancel", tr("Cancel")), ("ok", tr("Continue"))]);
    alert.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    alert.set_response_enabled("ok", false);
    alert.set_default_response(Some("ok"));
    alert.set_close_response("cancel");
    for row in [&first, &second] {
        let (first, second, alert) = (first.clone(), second.clone(), alert.downgrade());
        row.connect_changed(move |_| {
            let Some(alert) = alert.upgrade() else { return };
            let (a, b) = (first.text(), second.text());
            let differs = !b.is_empty() && !a.starts_with(b.as_str());
            if differs {
                second.add_css_class("error");
            } else {
                second.remove_css_class("error");
            }
            alert.set_response_enabled("ok", a.chars().count() >= backup::MIN_PASSWORD && a == b);
        });
    }
    alert.set_focus(Some(&first));
    (alert.choose_future(Some(parent)).await == "ok").then(|| first.text().to_string())
}

/// Asks for the password of an existing backup, with the reason why the previous one failed.
async fn ask_password(parent: &impl IsA<gtk::Widget>, error: Option<&str>) -> Option<String> {
    let row = password_row(tr("Password"));
    let alert = adw::AlertDialog::new(
        Some(tr("Password of the backup")),
        Some(tr("The one chosen when it was made.")),
    );
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&boxed(&[&row]));
    if let Some(e) = error {
        content.append(&gtk::Label::builder().label(e).wrap(true).css_classes(["error"]).build());
    }
    alert.set_extra_child(Some(&content));
    alert.add_responses(&[("cancel", tr("Cancel")), ("ok", tr("Continue"))]);
    alert.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("ok"));
    alert.set_close_response("cancel");
    alert.set_focus(Some(&row));
    (alert.choose_future(Some(parent)).await == "ok").then(|| row.text().to_string())
}

fn filter() -> gtk::FileFilter {
    let f = gtk::FileFilter::new();
    f.set_name(Some(tr("Rustlook backups")));
    f.add_suffix(backup::EXTENSION);
    f
}

/// Asks for a password and a place, and makes a backup there. Returns where it was left.
pub async fn make(parent: &impl IsA<gtk::Widget>, service: &Arc<Service>) -> Option<PathBuf> {
    let password = ask_new_password(parent).await?;
    let name =
        format!("Rustlook {}.{}", chrono::Local::now().format("%Y-%m-%d"), backup::EXTENSION);
    let path = gtk::FileDialog::builder()
        .title(tr("Save the backup"))
        .initial_name(name)
        .build()
        .save_future(window_of(parent).as_ref())
        .await
        .ok()?
        .path()?;
    let wait = busy(parent, tr("Making the backup… With a lot of mail it may take a few minutes."));
    let (svc, target) = (service.clone(), path.clone());
    let r = run_bg(async move { svc.back_up(&target, &password).await }).await;
    wait.force_close();
    match r {
        Ok(()) => Some(path),
        Err(e) => {
            show_error(parent, tr("The backup could not be made"), &e.to_string());
            None
        }
    }
}

/// Asks for a backup and its password, shows what is in it and, if accepted, restores it and
/// restarts Rustlook. It works without the database, in case it cannot be opened.
pub async fn restore(parent: &impl IsA<gtk::Widget>) {
    let all = gtk::FileFilter::new();
    all.set_name(Some(tr("All files")));
    all.add_pattern("*");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter());
    filters.append(&all);
    let picker = gtk::FileDialog::builder().title(tr("Restore a backup")).filters(&filters).build();
    let picked = picker.open_future(window_of(parent).as_ref()).await;
    let Some(file) = picked.ok().and_then(|f| f.path()) else { return };

    let mut error = None;
    let (password, summary) = loop {
        let Some(password) = ask_password(parent, error.as_deref()).await else { return };
        let (f, p) = (file.clone(), password.clone());
        match run_bg(async move { backup::read(&f, &p).await }).await {
            Ok(s) => break (password, s),
            Err(e) => error = Some(e.to_string()),
        }
    };
    let mut text = trf!(
        "Backup of {date}, with {n} messages.\nAccounts: {accounts}\n\nIt replaces everything \
         Rustlook has on this computer: mail, calendars, contacts, settings and passwords. \
         Rustlook will restart. You can go back from Preferences > Backups.",
        date = date(summary.created_at),
        n = summary.messages,
        accounts =
            if summary.accounts.is_empty() { "-".into() } else { summary.accounts.join(", ") }
    );
    text.push_str("\n\n");
    text.push_str(tr("If you sync your devices, it is left off on this one, so that they do not \
                      undo it. You can start it again in Preferences > Devices."));
    let alert = adw::AlertDialog::new(Some(tr("Restore this backup?")), Some(&text));
    alert.add_responses(&[("cancel", tr("Cancel")), ("restore", tr("Restore"))]);
    alert.set_response_appearance("restore", adw::ResponseAppearance::Destructive);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");
    if alert.choose_future(Some(parent)).await != "restore" {
        return;
    }
    let wait =
        busy(parent, tr("Restoring the backup… With a lot of mail it may take a few minutes."));
    let r = run_bg(prepare(file, password)).await;
    wait.force_close();
    match r {
        Ok(()) => restart(),
        Err(e) => show_error(parent, tr("The backup could not be restored"), &e),
    }
}

async fn prepare(file: PathBuf, password: String) -> Result<(), String> {
    let secrets = rustlook_secrets::Keyring::new().await.map_err(|e| e.to_string())?;
    let dir = rustlook_service::default_data_dir().map_err(|e| e.to_string())?;
    backup::prepare_restore(&dir, &secrets, &file, &password).await.map_err(|e| e.to_string())
}

/// Puts a restored backup in place, if there is one waiting. Before opening the database.
pub async fn finish_restore() -> Result<(), String> {
    run_bg(async {
        let dir = rustlook_service::default_data_dir().map_err(|e| e.to_string())?;
        let config = rustlook_service::config::default_config_path().map_err(|e| e.to_string())?;
        let secrets = rustlook_secrets::Keyring::new().await.map_err(|e| e.to_string())?;
        backup::apply_restore(&dir, Arc::new(secrets), &config).await.map_err(|e| e.to_string())?;
        Ok(())
    })
    .await
}

/// Button for the pages without the main window.
pub fn restore_button() -> gtk::Button {
    let button = gtk::Button::builder()
        .label(tr("Restore a backup…"))
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .build();
    button.connect_clicked(|b| {
        let b = b.clone();
        glib::spawn_future_local(async move { restore(&b).await });
    });
    button
}

/// Closes Rustlook, saving what is being written, and opens it again.
pub fn restart() {
    let Some(app) = gio::Application::default().and_downcast::<gtk::Application>() else { return };
    RESTART.store(true, Ordering::Relaxed);
    match app.windows().into_iter().find_map(|w| w.downcast::<adw::ApplicationWindow>().ok()) {
        Some(w) => background::quit(&w),
        None => app.quit(),
    }
}

/// Once the application has ended, starts it again if it was asked for.
pub fn reopen_if_asked() {
    if !RESTART.load(Ordering::Relaxed) {
        return;
    }
    let Ok(program) = std::env::current_exe() else { return };
    let mut command = std::process::Command::new(program);
    // In place of this process: the new one must not find this one still running.
    #[cfg(unix)]
    let error = Some(std::os::unix::process::CommandExt::exec(&mut command));
    #[cfg(not(unix))]
    let error = command.spawn().err();
    if let Some(e) = error {
        tracing::error!(error = %e, "could not open Rustlook again");
    }
}

/// Text about the last automatic backup.
pub fn last_text(b: &backup::BackupFile) -> String {
    format!("{} ({})", date(b.created_at), human_size(b.size as i64))
}

/// Shows a folder in the system's file manager.
pub fn show_folder(parent: &impl IsA<gtk::Widget>, path: &Path) {
    gtk::FileLauncher::new(Some(&gio::File::for_path(path))).open_containing_folder(
        window_of(parent).as_ref(),
        gio::Cancellable::NONE,
        |r| {
            if let Err(e) = r {
                tracing::warn!(error = %e, "could not show the folder");
            }
        },
    );
}

/// Makes the automatic backups when they are due. After a failure it waits longer, and it only
/// notifies the first time.
pub fn start_auto(service: &Arc<Service>) {
    let service = service.clone();
    glib::spawn_future_local(async move {
        let notified = Cell::new(false);
        // Not while everything else is starting.
        glib::timeout_future_seconds(120).await;
        loop {
            let svc = service.clone();
            let failed = match run_bg(async move { svc.auto_back_up().await }).await {
                Ok(made) => {
                    if made.is_some() {
                        tracing::info!("automatic backup made");
                        notified.set(false);
                    }
                    false
                }
                Err(e) => {
                    tracing::warn!(error = %e, "automatic backup");
                    if !notified.replace(true) {
                        notify_failure(&e.to_string());
                    }
                    true
                }
            };
            let minutes = if failed { 60 } else { CHECK_MINUTES };
            glib::timeout_future_seconds(minutes * 60).await;
        }
    });
}

fn notify_failure(error: &str) {
    let Some(app) = gio::Application::default() else { return };
    let n = gio::Notification::new(tr("The automatic backup could not be made"));
    n.set_body(Some(error));
    n.set_icon(&gio::ThemedIcon::new(crate::APP_ID));
    n.set_default_action("app.activate");
    app.send_notification(Some(NOTICE_ID), &n);
}
