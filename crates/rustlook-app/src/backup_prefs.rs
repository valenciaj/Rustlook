// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → Backups: make one, restore one and the automatic ones (`[backup]` in config.toml).

use crate::attachments::human_size;
use crate::icons::RowIcon;
use crate::{backup_ui, run_bg};
use adw::prelude::*;
use gtk::glib;
use rustlook_core::config::Config;
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

pub struct BackupPrefs {
    service: Arc<Service>,
    auto: adw::SwitchRow,
    folder: Rc<RefCell<String>>,
    folder_row: adw::ActionRow,
    every: adw::SpinRow,
    keep: adw::SpinRow,
    password: adw::ActionRow,
    now: adw::ActionRow,
    run: gtk::Button,
    has_password: Cell<bool>,
}

fn spin(title: &str, subtitle: &str, max: f64, value: u32) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(1.0, max, 1.0);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_value(f64::from(value));
    row
}

fn action_row(title: &str, icon: &str, action: &str) -> (adw::ActionRow, gtk::Button) {
    let row = adw::ActionRow::builder().title(title).use_markup(false).build().with_icon(icon);
    let button = gtk::Button::builder().label(action).valign(gtk::Align::Center).build();
    row.add_suffix(&button);
    (row, button)
}

fn toast(dialog: &adw::PreferencesDialog, text: &str) {
    dialog.add_toast(adw::Toast::builder().title(text).use_markup(false).timeout(10).build());
}

impl BackupPrefs {
    pub fn build(dialog: &adw::PreferencesDialog, service: &Arc<Service>, c: &Config) -> Rc<Self> {
        let page = adw::PreferencesPage::builder()
            .title(tr("Backups"))
            .icon_name("drive-harddisk-symbolic")
            .build();
        dialog.add(&page);
        page.add(&manual_group(dialog, service));

        let b = &c.backup;
        let (folder_row, choose) = action_row(tr("Folder"), "folder-symbolic", tr("Choose…"));
        let (password, set_password) =
            action_row(tr("Password"), "dialog-password-symbolic", tr("Change…"));
        let (now, run) =
            action_row(tr("Latest backup"), "document-save-symbolic", tr("Back up now"));
        let p = Rc::new(Self {
            service: service.clone(),
            auto: adw::SwitchRow::builder()
                .title(tr("Back up automatically"))
                .subtitle(tr("Choose a folder and a password first"))
                .active(b.auto)
                .build()
                .with_icon("document-open-recent-symbolic"),
            folder: Rc::new(RefCell::new(b.folder.clone())),
            folder_row,
            every: spin(
                tr("Every (days)"),
                tr("While Rustlook is open; otherwise, when it opens"),
                365.0,
                b.every_days,
            )
            .with_icon("x-office-calendar-symbolic"),
            keep: spin(tr("Backups to keep"), tr("The oldest ones are deleted"), 100.0, b.keep)
                .with_icon("edit-copy-symbolic"),
            password,
            now,
            run,
            has_password: Cell::new(false),
        });
        let group = adw::PreferencesGroup::builder()
            .title(tr("Automatic backups"))
            .description(tr(
                "Best on another disk or in a folder that is synced to the cloud: they are \
                 encrypted.",
            ))
            .build();
        for row in [
            p.folder_row.upcast_ref::<gtk::Widget>(),
            p.password.upcast_ref(),
            p.auto.upcast_ref(),
            p.every.upcast_ref(),
            p.keep.upcast_ref(),
            p.now.upcast_ref(),
        ] {
            group.add(row);
        }
        page.add(&group);
        p.refresh();

        let (p2, d) = (p.clone(), dialog.clone());
        choose.connect_clicked(move |_| {
            let (p, d) = (p2.clone(), d.clone());
            glib::spawn_future_local(async move { p.choose_folder(&d).await });
        });
        let (p2, d) = (p.clone(), dialog.clone());
        set_password.connect_clicked(move |_| {
            let (p, d) = (p2.clone(), d.clone());
            glib::spawn_future_local(async move { p.change_password(&d).await });
        });
        let (p2, d) = (p.clone(), dialog.clone());
        p.run.connect_clicked(move |_| {
            let (p, d) = (p2.clone(), d.clone());
            glib::spawn_future_local(async move { p.run_now(&d).await });
        });
        p
    }

    pub fn apply(&self, c: &mut Config) {
        c.backup.auto = self.auto.is_active();
        c.backup.folder = self.folder.borrow().clone();
        c.backup.every_days = self.every.value() as u32;
        c.backup.keep = self.keep.value() as u32;
    }

    /// The settings on screen, from now on.
    fn use_values(&self) {
        let mut c = self.service.settings();
        self.apply(&mut c);
        self.service.set_settings(&c);
    }

    /// Updates what depends on the folder, the password and the backups there are.
    fn refresh(self: &Rc<Self>) {
        let p = self.clone();
        glib::spawn_future_local(async move {
            let svc = p.service.clone();
            let (has_password, backups) =
                run_bg(async move { (svc.has_backup_password().await, svc.backups().await) }).await;
            let folder = p.folder.borrow().clone();
            p.has_password.set(has_password.unwrap_or(false));
            p.folder_row.set_subtitle(if folder.is_empty() { tr("None chosen") } else { &folder });
            p.password.set_subtitle(if p.has_password.get() {
                tr("Stored in the keyring. Changing it does not change the backups already made")
            } else {
                tr("Not set")
            });
            let ready = p.has_password.get() && !folder.is_empty();
            // It can always be turned off.
            p.auto.set_sensitive(ready || p.auto.is_active());
            p.auto.set_subtitle(if ready {
                ""
            } else {
                tr("Choose a folder and a password first")
            });
            p.run.set_sensitive(ready);
            p.now.set_subtitle(&match backups {
                Ok(list) => match list.first() {
                    Some(b) => backup_ui::last_text(b),
                    None => tr("There are none yet").into(),
                },
                Err(e) => format!("Error: {e}"),
            });
        });
    }

    async fn choose_folder(self: &Rc<Self>, dialog: &adw::PreferencesDialog) {
        let window = dialog.root().and_downcast::<gtk::Window>();
        let picker = gtk::FileDialog::builder().title(tr("Folder of the backups")).build();
        let picked = picker.select_folder_future(window.as_ref()).await;
        let Some(path) = picked.ok().and_then(|f| f.path()) else { return };
        match path.to_str() {
            Some(s) => *self.folder.borrow_mut() = s.to_string(),
            None => return toast(dialog, tr("the path of the file is not valid")),
        }
        self.use_values();
        self.refresh();
    }

    async fn change_password(self: &Rc<Self>, dialog: &adw::PreferencesDialog) {
        let Some(password) = backup_ui::ask_new_password(dialog).await else { return };
        let svc = self.service.clone();
        if let Err(e) = run_bg(async move { svc.set_backup_password(&password).await }).await {
            toast(dialog, &e.to_string());
        }
        self.refresh();
    }

    async fn run_now(self: &Rc<Self>, dialog: &adw::PreferencesDialog) {
        self.use_values();
        self.run.set_sensitive(false);
        self.now.set_subtitle(tr("Making the backup…"));
        let svc = self.service.clone();
        if let Err(e) = run_bg(async move { svc.back_up_to_folder().await }).await {
            toast(dialog, &trf!("The backup could not be made: {e}", e = e));
        }
        self.refresh();
    }
}

/// Making and restoring by hand.
fn manual_group(dialog: &adw::PreferencesDialog, service: &Arc<Service>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(tr("Backup"))
        .description(tr(
            "A single encrypted file with everything: mail, calendars, contacts, settings and \
             passwords. It can be restored here or on another computer.",
        ))
        .build();
    let (row, button) =
        action_row(tr("Make a backup"), "document-save-as-symbolic", tr("Make a backup…"));
    row.set_subtitle(tr("In a file, wherever you want"));
    group.add(&row);
    let (d, svc) = (dialog.clone(), service.clone());
    button.connect_clicked(move |_| {
        let (d, svc) = (d.clone(), svc.clone());
        glib::spawn_future_local(async move {
            let Some(path) = backup_ui::make(&d, &svc).await else { return };
            let done = adw::Toast::builder()
                .title(tr("Backup made"))
                .button_label(tr("Show"))
                .timeout(10)
                .build();
            let d2 = d.clone();
            done.connect_button_clicked(move |_| backup_ui::show_folder(&d2, &path));
            d.add_toast(done);
        });
    });

    let (row, button) =
        action_row(tr("Restore a backup"), "document-revert-symbolic", tr("Choose file…"));
    row.set_subtitle(tr("Replaces everything there is now"));
    group.add(&row);
    let d = dialog.clone();
    button.connect_clicked(move |_| {
        let d = d.clone();
        glib::spawn_future_local(async move { backup_ui::restore(&d).await });
    });

    if let Some(size) = service.replaced_data() {
        group.add(&undo_row(dialog, service, &group, size));
    }
    group
}

/// Going back to what there was before the last restore, or deleting it.
fn undo_row(
    dialog: &adw::PreferencesDialog,
    service: &Arc<Service>,
    group: &adw::PreferencesGroup,
    size: u64,
) -> adw::ActionRow {
    let (row, undo) = action_row(tr("Undo the last restore"), "edit-undo-symbolic", tr("Undo…"));
    row.set_subtitle(&trf!(
        "What there was before is still kept ({size})",
        size = human_size(size as i64)
    ));
    let delete = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(tr("Delete it"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    row.add_suffix(&delete);

    let ask = |heading: &str, body: &str, action: &str| {
        let alert = adw::AlertDialog::new(Some(heading), Some(body));
        alert.add_responses(&[("cancel", tr("Cancel")), ("ok", action)]);
        alert.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        alert
    };
    let (d, svc) = (dialog.clone(), service.clone());
    undo.connect_clicked(move |_| {
        let alert = ask(
            tr("Undo the last restore?"),
            tr("Rustlook will restart with what there was before restoring. What has changed \
                since then is kept, and you can come back to it in the same way."),
            tr("Undo"),
        );
        let (d2, svc) = (d.clone(), svc.clone());
        alert.connect_response(Some("ok"), move |_, _| match svc.undo_restore() {
            Ok(()) => backup_ui::restart(),
            Err(e) => toast(&d2, &e.to_string()),
        });
        alert.present(Some(&d));
    });
    let (d, svc, row2, group) = (dialog.clone(), service.clone(), row.clone(), group.downgrade());
    delete.connect_clicked(move |_| {
        let alert = ask(
            tr("Delete what there was before restoring?"),
            tr("It frees space, but the last restore can no longer be undone."),
            tr("Delete"),
        );
        let (d2, svc, row, group) = (d.clone(), svc.clone(), row2.clone(), group.clone());
        alert.connect_response(Some("ok"), move |_, _| match svc.delete_replaced_data() {
            Ok(()) => {
                if let Some(g) = group.upgrade() {
                    g.remove(&row);
                }
            }
            Err(e) => toast(&d2, &e.to_string()),
        });
        alert.present(Some(&d));
    });
    row
}
