// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → Storage: every setting of `[storage]` in config.toml, the secret key (in the
//! keyring) and the files shared with a link.

use crate::attachments::human_size;
use crate::icons::RowIcon;
use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::config::{Config, LinkKind, StorageConfig};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use rustlook_service::storage_move::MoveReport;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone)]
pub struct StoragePrefs {
    service: Arc<Service>,
    enabled: adw::SwitchRow,
    endpoint: adw::EntryRow,
    region: adw::EntryRow,
    bucket: adw::EntryRow,
    prefix: adw::EntryRow,
    path_style: adw::SwitchRow,
    access_key: adw::EntryRow,
    secret: adw::PasswordEntryRow,
    store: adw::SwitchRow,
    min_size: adw::SpinRow,
    keep_local: adw::SwitchRow,
    encrypt: adw::SwitchRow,
    link: adw::ComboRow,
    link_days: adw::SpinRow,
    public_url: adw::EntryRow,
    suggest: adw::SpinRow,
    delete_days: adw::SpinRow,
    /// Copying to another bucket: until it ends, the one in use must not change.
    moving: Rc<Cell<bool>>,
}

fn spin(title: &str, subtitle: &str, min: f64, max: f64, value: u32) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(min, max, 1.0);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_value(f64::from(value));
    row
}

fn switch(title: &str, subtitle: &str, active: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build()
}

fn entry(title: &str, text: &str) -> adw::EntryRow {
    adw::EntryRow::builder().title(title).text(text).build()
}

impl StoragePrefs {
    pub fn build(dialog: &adw::PreferencesDialog, service: &Arc<Service>, c: &Config) -> Self {
        let s = &c.storage;
        let p = Self {
            service: service.clone(),
            enabled: switch(
                tr("Use S3 storage"),
                tr("Amazon S3, MinIO, Cloudflare R2, Backblaze B2, Wasabi…"),
                s.enabled,
            )
            .with_icon("folder-remote-symbolic"),
            endpoint: entry(tr("Server address"), &s.endpoint).with_icon("network-server-symbolic"),
            region: entry(tr("Region (empty: us-east-1)"), &s.region)
                .with_icon("mark-location-symbolic"),
            bucket: entry(tr("Bucket"), &s.bucket).with_icon("drive-harddisk-symbolic"),
            prefix: entry(tr("Folder in the bucket"), &s.prefix).with_icon("folder-symbolic"),
            path_style: switch(
                tr("Bucket in the path"),
                tr("server/bucket. If off: bucket.server, as Amazon prefers"),
                s.path_style,
            )
            .with_icon("network-workgroup-symbolic"),
            access_key: entry(tr("Access key"), &s.access_key).with_icon("avatar-default-symbolic"),
            secret: adw::PasswordEntryRow::builder()
                .title(tr("Secret key"))
                .build()
                .with_icon("dialog-password-symbolic"),
            store: switch(
                tr("Store attachments in the bucket"),
                tr("Uploads those of all your mail, received and sent"),
                s.store_attachments,
            )
            .with_icon("mail-attachment-symbolic"),
            min_size: spin(
                tr("From this size (KB)"),
                tr("Smaller ones stay on this computer only"),
                0.0,
                1024.0 * 1024.0,
                s.min_attachment_kb,
            )
            .with_icon("view-list-symbolic"),
            keep_local: switch(
                tr("Keep a copy on this computer"),
                tr("If off, it takes less space, but opening them needs a connection"),
                s.keep_local,
            )
            .with_icon("computer-symbolic"),
            encrypt: switch(
                tr("Encrypt before uploading"),
                tr("Only this Rustlook can open them. Those already uploaded are replaced by \
                    encrypted copies"),
                s.encrypt_attachments,
            )
            .with_icon("channel-secure-symbolic"),
            link: adw::ComboRow::builder()
                .title(tr("Type of link"))
                .subtitle(tr(
                    "Private: signed, and it expires. Public: it does not expire, but you must \
                     make the “shared” folder of the bucket readable by anyone",
                ))
                .model(&gtk::StringList::new(&[tr("Private"), tr("Public")]))
                .selected(u32::from(s.link == LinkKind::Public))
                .build()
                .with_icon("emblem-shared-symbolic"),
            link_days: spin(
                tr("Links work for (days)"),
                tr("Counted from sending. S3 does not allow more than 7"),
                1.0,
                7.0,
                s.link_days,
            )
            .with_icon("document-open-recent-symbolic"),
            public_url: entry(tr("Public address (empty: the server's)"), &s.public_url)
                .with_icon("web-browser-symbolic"),
            suggest: spin(
                tr("Offer a link from (MB)"),
                tr("When attaching large files. 0: never"),
                0.0,
                5.0 * 1024.0,
                s.suggest_link_mb,
            )
            .with_icon("dialog-question-symbolic"),
            delete_days: spin(
                tr("Delete shared files after (days)"),
                tr("0: never. A file is never deleted while its link works"),
                0.0,
                3650.0,
                s.delete_shared_days,
            )
            .with_icon("user-trash-symbolic"),
            moving: Rc::default(),
        };
        p.endpoint.set_input_purpose(gtk::InputPurpose::Url);
        p.public_url.set_input_purpose(gtk::InputPurpose::Url);

        let page = adw::PreferencesPage::builder()
            .title(tr("Storage"))
            .name("storage")
            .icon_name("folder-remote-symbolic")
            .build();
        dialog.add(&page);
        let group = |title: &str, description: &str, rows: &[&gtk::Widget]| {
            let g = adw::PreferencesGroup::builder().title(title).description(description).build();
            for r in rows {
                g.add(*r);
            }
            page.add(&g);
            g
        };
        group(
            tr("S3 storage"),
            tr("A bucket of your own for attachments and for the files you send as links. The \
                secret key is stored in the keyring."),
            &[p.enabled.upcast_ref()],
        );
        let server = group(
            tr("Server"),
            "",
            &[
                p.endpoint.upcast_ref(),
                p.region.upcast_ref(),
                p.bucket.upcast_ref(),
                p.prefix.upcast_ref(),
                p.path_style.upcast_ref(),
                p.access_key.upcast_ref(),
                p.secret.upcast_ref(),
            ],
        );
        server.add(&p.test_row());
        let attachments = group(
            tr("Attachments"),
            "",
            &[
                p.store.upcast_ref(),
                p.encrypt.upcast_ref(),
                p.min_size.upcast_ref(),
                p.keep_local.upcast_ref(),
            ],
        );
        let upload = p.upload_row(dialog);
        attachments.add(&upload);
        // Also with the storage disabled: what was uploaded is still there.
        let transfer = group(
            tr("Move what is already uploaded"),
            tr("Nothing is deleted from the bucket."),
            &[],
        );
        transfer.add(&p.restore_row(dialog));
        let links = group(
            tr("Links to files"),
            tr("When composing, the link button uploads a file and writes its address in the \
                message. These files are not encrypted: whoever runs the storage, or has the \
                link, can read them."),
            &[
                p.link.upcast_ref(),
                p.link_days.upcast_ref(),
                p.public_url.upcast_ref(),
                p.suggest.upcast_ref(),
                p.delete_days.upcast_ref(),
            ],
        );
        let shared = group(tr("Shared files"), "", &[]);
        let list = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        shared.add(&list);
        refresh_shared(&list, service, dialog);
        transfer.add(&p.move_row(dialog, &list, &upload));

        // What is left out by other settings.
        let update = {
            let p = p.clone();
            move || {
                let on = p.enabled.is_active();
                for g in [&server, &attachments, &links] {
                    g.set_sensitive(on);
                }
                p.min_size.set_sensitive(p.store.is_active());
                p.keep_local.set_sensitive(p.store.is_active());
                p.encrypt.set_sensitive(p.store.is_active());
                let public = p.link.selected() == 1;
                p.link_days.set_visible(!public);
                p.public_url.set_visible(public);
            }
        };
        update();
        let f = update.clone();
        p.enabled.connect_active_notify(move |_| f());
        let f = update.clone();
        p.store.connect_active_notify(move |_| f());
        p.link.connect_selected_notify(move |_| update());

        // Say whether there is a key already, without showing it.
        {
            let (svc, row) = (service.clone(), p.secret.clone());
            glib::spawn_future_local(async move {
                let has = run_bg(async move { svc.has_storage_secret().await }).await;
                if has.unwrap_or(false) {
                    row.set_title(tr("Secret key (stored; type to change it)"));
                }
            });
        }
        p
    }

    fn typed_secret(&self) -> Option<String> {
        Some(self.secret.text().trim().to_string()).filter(|s| !s.is_empty())
    }

    fn values(&self) -> StorageConfig {
        let text = |e: &adw::EntryRow| e.text().trim().to_string();
        let n = |s: &adw::SpinRow| s.value() as u32;
        StorageConfig {
            enabled: self.enabled.is_active(),
            endpoint: text(&self.endpoint),
            region: text(&self.region),
            bucket: text(&self.bucket),
            access_key: text(&self.access_key),
            path_style: self.path_style.is_active(),
            prefix: text(&self.prefix),
            store_attachments: self.store.is_active(),
            min_attachment_kb: n(&self.min_size),
            keep_local: self.keep_local.is_active(),
            encrypt_attachments: self.encrypt.is_active(),
            link: if self.link.selected() == 1 { LinkKind::Public } else { LinkKind::Signed },
            link_days: n(&self.link_days),
            public_url: text(&self.public_url),
            suggest_link_mb: n(&self.suggest),
            delete_shared_days: n(&self.delete_days),
        }
    }

    pub fn apply(&self, c: &mut Config) {
        let new = self.values();
        // If it is being copied, the bucket changes by itself at the end.
        c.storage = if self.moving.get() { new.with_bucket_of(&c.storage) } else { new };
    }

    /// Stores the secret key if a new one was typed.
    pub fn save_secret(&self) {
        let Some(secret) = self.typed_secret().filter(|_| !self.moving.get()) else { return };
        let svc = self.service.clone();
        crate::RUNTIME.spawn(async move {
            if let Err(e) = svc.set_storage_secret(&secret).await {
                tracing::error!(error = %e, "could not store the S3 secret key");
            }
        });
    }

    /// Checks what is typed, before saving it.
    fn test_row(&self) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(tr("Check the connection"))
            .subtitle(tr("Uploads, reads and deletes a small test file"))
            .build()
            .with_icon("network-transmit-receive-symbolic");
        let button = gtk::Button::builder().label(tr("Check")).valign(gtk::Align::Center).build();
        row.add_suffix(&button);
        let (p, result) = (self.clone(), row.clone());
        button.connect_clicked(move |b| {
            b.set_sensitive(false);
            result.set_subtitle(tr("Connecting…"));
            let (svc, c, secret) = (p.service.clone(), p.values(), p.typed_secret());
            let (b, result) = (b.clone(), result.clone());
            glib::spawn_future_local(async move {
                let r = run_bg(async move { svc.test_storage(&c, secret.as_deref()).await }).await;
                b.set_sensitive(true);
                let text = match r {
                    Ok(()) => tr("The storage works").to_string(),
                    Err(e) => trf!("It does not work: {e}", e = e),
                };
                result.set_subtitle(&glib::markup_escape_text(&text));
            });
        });
        row
    }

    /// Brings back the attachments that are only in the bucket.
    fn restore_row(&self, dialog: &adw::PreferencesDialog) -> adw::ActionRow {
        let (row, button) = action_row(
            tr("Bring attachments back to this computer"),
            "document-save-symbolic",
            tr("Bring back"),
        );
        let refresh = {
            let (svc, row, button) = (self.service.clone(), row.clone(), button.clone());
            move || {
                let (n, size) = svc.store().only_remote_totals().unwrap_or_default();
                button.set_sensitive(n > 0);
                row.set_subtitle(&match n {
                    0 => tr("There are none that are only in the bucket").to_string(),
                    n => trf!("Only in the bucket: {n} ({size})", n = n, size = human_size(size)),
                });
            }
        };
        refresh();
        let (p, d, row2) = (self.clone(), dialog.clone(), row.clone());
        button.connect_clicked(move |b| {
            b.set_sensitive(false);
            // Otherwise they would be removed again.
            p.keep_local.set_active(true);
            let (svc, d, refresh) = (p.service.clone(), d.clone(), refresh.clone());
            let progress = show_progress(&row2);
            glib::spawn_future_local(async move {
                let r = run_bg(async move { svc.restore_attachments(&progress).await }).await;
                refresh();
                toast(&d, &result_text(r, tr("Attachments brought back")));
            });
        });
        row
    }

    /// Copies everything to the bucket on screen, if it is not the one in use. Meanwhile,
    /// `upload` is disabled: it would change to the new one without copying.
    fn move_row(
        &self,
        dialog: &adw::PreferencesDialog,
        shared: &gtk::ListBox,
        upload: &adw::ActionRow,
    ) -> adw::ActionRow {
        let (row, button) = action_row(
            tr("Copy everything to another bucket"),
            "edit-copy-symbolic",
            tr("Copy and change"),
        );
        let refresh = {
            let (p, row, button, upload) =
                (self.clone(), row.clone(), button.clone(), upload.clone());
            move || {
                if p.moving.get() {
                    return;
                }
                let (old, new) = (p.service.settings().storage, p.values());
                let any = p.service.store().has_remote_objects().unwrap_or(false);
                let other = any && !old.same_bucket(&new);
                upload.set_sensitive(!other);
                button.set_sensitive(other && !new.endpoint.is_empty() && !new.bucket.is_empty());
                row.set_subtitle(&glib::markup_escape_text(&if other {
                    trf!(
                        "From “{old}” to “{new}”. If you close without copying, what is in the \
                         old one stays there",
                        old = old.bucket,
                        new = new.bucket
                    )
                } else {
                    tr("Type the details of the new one in Server, and then copy from here")
                        .to_string()
                }));
            }
        };
        refresh();
        for e in [&self.endpoint, &self.bucket] {
            let refresh = refresh.clone();
            e.connect_changed(move |_| refresh());
        }
        let (p, d, row2, shared) = (self.clone(), dialog.clone(), row.clone(), shared.clone());
        button.connect_clicked(move |b| {
            b.set_sensitive(false);
            p.moving.set(true);
            p.set_server_editable(false);
            let (svc, target, secret) = (p.service.clone(), p.values(), p.typed_secret());
            let progress = show_progress(&row2);
            let (p, d, shared, refresh) = (p.clone(), d.clone(), shared.clone(), refresh.clone());
            glib::spawn_future_local(async move {
                let r = run_bg(async move {
                    svc.move_storage(&target, secret.as_deref(), &progress).await
                })
                .await;
                p.moving.set(false);
                p.set_server_editable(true);
                refresh();
                refresh_shared(&shared, &p.service, &d);
                toast(&d, &result_text(r, tr("Bucket changed. Files copied")));
            });
        });
        row
    }

    fn set_server_editable(&self, on: bool) {
        let rows: [&gtk::Widget; 7] = [
            self.endpoint.upcast_ref(),
            self.region.upcast_ref(),
            self.bucket.upcast_ref(),
            self.prefix.upcast_ref(),
            self.path_style.upcast_ref(),
            self.access_key.upcast_ref(),
            self.secret.upcast_ref(),
        ];
        for r in rows {
            r.set_sensitive(on);
        }
    }

    /// Uploads now, with the settings on screen.
    fn upload_row(&self, dialog: &adw::PreferencesDialog) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(tr("Upload now"))
            .subtitle(tr("Otherwise, it is done in the background after syncing mail"))
            .build()
            .with_icon("send-to-symbolic");
        let button = gtk::Button::builder().label(tr("Upload")).valign(gtk::Align::Center).build();
        row.add_suffix(&button);
        let (p, d) = (self.clone(), dialog.clone());
        button.connect_clicked(move |b| {
            let mut c = p.service.settings();
            p.apply(&mut c);
            p.service.set_settings(&c);
            b.set_sensitive(false);
            let (svc, secret) = (p.service.clone(), p.typed_secret());
            let (b, d) = (b.clone(), d.clone());
            glib::spawn_future_local(async move {
                let r = run_bg(async move {
                    if let Some(s) = secret {
                        svc.set_storage_secret(&s).await?;
                    }
                    svc.sync_storage().await
                })
                .await;
                b.set_sensitive(true);
                let text = match r {
                    Ok(r) if r.encrypted > 0 => trf!(
                        "Attachments uploaded: {n}. Encrypted those already there: {old}",
                        n = r.uploaded,
                        old = r.encrypted
                    ),
                    Ok(r) => trf!("Attachments uploaded: {n}", n = r.uploaded),
                    Err(e) => trf!("Could not upload: {e}", e = e),
                };
                d.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
            });
        });
        row
    }
}

fn action_row(title: &str, icon: &str, action: &str) -> (adw::ActionRow, gtk::Button) {
    let row = adw::ActionRow::builder().title(title).build().with_icon(icon);
    let button = gtk::Button::builder().label(action).valign(gtk::Align::Center).build();
    row.add_suffix(&button);
    (row, button)
}

/// Function that shows in the subtitle of `row` how much is done; it can be called from any
/// thread.
fn show_progress(row: &adw::ActionRow) -> impl Fn(usize, usize) + Send + Sync + 'static {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(usize, usize)>();
    row.set_subtitle(tr("Connecting…"));
    let row = row.clone();
    glib::spawn_future_local(async move {
        while let Some((done, total)) = rx.recv().await {
            row.set_subtitle(&trf!("{done} of {total}…", done = done, total = total));
        }
    });
    move |done, total| {
        let _ = tx.send((done, total));
    }
}

fn result_text(r: rustlook_service::Result<MoveReport>, done: &str) -> String {
    match r {
        Ok(MoveReport { moved, missing: 0 }) => format!("{done}: {moved}"),
        Ok(MoveReport { moved, missing }) => {
            format!("{done}: {moved}. {}", trf!("Not found: {n}", n = missing))
        }
        Err(e) => trf!("It was not finished: {e}. Try again to go on", e = e),
    }
}

fn toast(dialog: &adw::PreferencesDialog, text: &str) {
    // Long enough to be read: it comes after a long wait.
    dialog.add_toast(adw::Toast::builder().title(text).use_markup(false).timeout(10).build());
}

fn refresh_shared(list: &gtk::ListBox, service: &Arc<Service>, dialog: &adw::PreferencesDialog) {
    list.remove_all();
    let files = service.store().shared_files().unwrap_or_default();
    if files.is_empty() {
        list.append(
            &adw::ActionRow::builder()
                .title(tr("You have not shared any files"))
                .build()
                .with_icon("dialog-information-symbolic"),
        );
    }
    for f in files {
        let day = |d: chrono::DateTime<chrono::Utc>| {
            d.with_timezone(&chrono::Local).format("%d/%m/%Y").to_string()
        };
        let state = match f.expires_at {
            None => tr("the link does not expire").to_string(),
            Some(e) if e < chrono::Utc::now() => tr("link expired").to_string(),
            Some(e) => trf!("link until {date}", date = day(e)),
        };
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&f.filename)
            .subtitle(format!("{} · {} · {state}", human_size(f.size), day(f.created_at)))
            .build()
            .with_icon("text-x-generic-symbolic");
        let flat = |icon: &str, tip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build()
        };
        let copy = flat("edit-copy-symbolic", tr("Copy a new link"));
        let delete = flat("user-trash-symbolic", tr("Delete the file (its links stop working)"));
        row.add_suffix(&copy);
        row.add_suffix(&delete);
        list.append(&row);
        {
            let (list, svc, d, id) = (list.clone(), service.clone(), dialog.clone(), f.id);
            copy.connect_clicked(move |_| {
                let (list, svc, d) = (list.clone(), svc.clone(), d.clone());
                glib::spawn_future_local(async move {
                    let s2 = svc.clone();
                    let text = match run_bg(async move { s2.renew_link(id).await }).await {
                        Ok(f) => {
                            d.clipboard().set_text(&f.url);
                            tr("Link copied").to_string()
                        }
                        Err(e) => trf!("Could not create the link: {e}", e = e),
                    };
                    refresh_shared(&list, &svc, &d);
                    d.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
                });
            });
        }
        let (list, svc, d) = (list.clone(), service.clone(), dialog.clone());
        delete.connect_clicked(move |_| {
            let alert = adw::AlertDialog::new(
                Some(&trf!("Delete “{name}”?", name = f.filename)),
                Some(tr(
                    "It is deleted from the bucket. Whoever has the link will no longer be able \
                         to download it.",
                )),
            );
            alert.add_responses(&[("cancel", tr("Cancel")), ("delete", tr("Delete"))]);
            alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            let (list, svc, d2, id) = (list.clone(), svc.clone(), d.clone(), f.id);
            alert.connect_response(Some("delete"), move |_, _| {
                let (list, svc, d) = (list.clone(), svc.clone(), d2.clone());
                glib::spawn_future_local(async move {
                    let s2 = svc.clone();
                    let r = run_bg(async move { s2.delete_shared_file(id).await }).await;
                    if let Err(e) = r {
                        let text = trf!("Could not delete: {e}", e = e);
                        d.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
                    }
                    refresh_shared(&list, &svc, &d);
                });
            });
            alert.present(Some(&d));
        });
    }
}
