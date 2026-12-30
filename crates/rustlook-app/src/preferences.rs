// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences: general, mail and calendar settings, REST API, access tokens, OAuth
//! applications and CalDAV/CardDAV accounts.
//!
//! Edits `~/.config/rustlook/config.toml`. API changes take effect when
//! Rustlook restarts; tokens work right away.

use crate::icons::RowIcon;
use crate::prefs_dialog::PrefsDialog;
use adw::prelude::*;
use rustlook_core::config::{AfterRemoving, ComposeFormat, Config, Layout, WeekStart};
use rustlook_core::device_sync::rebase_settings;
use rustlook_core::{AuthMethod, OAuthProvider};
use rustlook_i18n::{tr, trf};
use rustlook_service::{Service, config};
use std::cell::RefCell;
use std::net::IpAddr;
use std::sync::Arc;

pub fn present(window: &adw::ApplicationWindow, service: &Arc<Service>) {
    present_at(window, service, None);
}

/// Opens Preferences on the page `page` (its name), if given.
pub fn present_at(window: &adw::ApplicationWindow, service: &Arc<Service>, open: Option<&str>) {
    if let Some(dialog) = PrefsDialog::current() {
        if open.is_some() {
            dialog.open_page(open);
        }
        return dialog.present();
    }
    let path = match config::default_config_path() {
        Ok(p) => p,
        Err(e) => return error_dialog(window, &e.to_string()),
    };
    let loaded = match config::load(&path) {
        Ok(c) => c,
        Err(e) => return error_dialog(window, &e.to_string()),
    };

    let dialog = PrefsDialog::new();
    let notifications = crate::notifications::Prefs::build(&dialog, service, &loaded);
    let appearance = crate::appearance::page(&dialog, &loaded);
    let keyboard = crate::keyboard_prefs::page(&dialog, &loaded);
    let task_prefs = crate::task_prefs::TaskPrefs::build(&dialog, &loaded);
    let note_prefs = crate::note_prefs::NotePrefs::build(&dialog, &loaded);
    let page = adw::PreferencesPage::builder()
        .name("api")
        .title(tr("REST API"))
        .icon_name("network-server-symbolic")
        .build();
    dialog.add(&page);

    // ---------- API ----------
    let api = adw::PreferencesGroup::builder()
        .title(tr("REST API"))
        .description(trf!(
            "Other applications can read and send mail with this API. Changes take effect \
                when Rustlook restarts.\n{}",
            path.display()
        ))
        .build();
    let enabled = adw::SwitchRow::builder()
        .title(tr("Enable the API"))
        .active(loaded.api.enabled)
        .build()
        .with_icon("system-shutdown-symbolic");
    let network = adw::SwitchRow::builder()
        .title(tr("Network access"))
        .subtitle(tr(
            "If off, it can only be reached from this computer (127.0.0.1). Network access \
                requires a token.",
        ))
        .active(loaded.api.network)
        .build()
        .with_icon("network-workgroup-symbolic");
    let bind = adw::EntryRow::builder()
        .title(tr("Network address"))
        .text(loaded.api.bind.to_string())
        .build()
        .with_icon("network-server-symbolic");
    let port =
        adw::SpinRow::with_range(1.0, 65535.0, 1.0).with_icon("network-transmit-receive-symbolic");
    port.set_title(tr("Port"));
    port.set_value(loaded.api.port.into());
    api.add(&enabled);
    api.add(&network);
    api.add(&bind);
    api.add(&port);
    page.add(&api);

    let sync_rows = {
        let (enabled, network, bind, port) =
            (enabled.clone(), network.clone(), bind.clone(), port.clone());
        move || {
            let on = enabled.is_active();
            network.set_sensitive(on);
            port.set_sensitive(on);
            bind.set_sensitive(on && network.is_active());
        }
    };
    sync_rows();
    {
        let f = sync_rows.clone();
        enabled.connect_active_notify(move |_| f());
        let f = sync_rows;
        network.connect_active_notify(move |_| f());
    }

    // ---------- Tokens ----------
    let tokens = adw::PreferencesGroup::builder()
        .title(tr("Access tokens"))
        .description(tr("Each application uses its token in the Authorization: Bearer header."))
        .build();
    page.add(&tokens);
    let new_token = adw::EntryRow::builder()
        .title(tr("Name of the new token"))
        .show_apply_button(true)
        .build()
        .with_icon("list-add-symbolic");
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    tokens.add(&list);
    let create_box = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .margin_top(12)
        .build();
    create_box.append(&new_token);
    tokens.add(&create_box);
    refresh_tokens(&list, service);
    {
        let (svc, list, d) = (service.clone(), list.clone(), dialog.clone());
        new_token.connect_apply(move |row| {
            let name = row.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            match svc.create_api_token(&name) {
                Ok(token) => {
                    row.set_text("");
                    refresh_tokens(&list, &svc);
                    show_token(&d, &name, &token);
                }
                Err(e) => d.add_toast(adw::Toast::new(&trf!("Could not create: {e}", e = e))),
            }
        });
    }

    crate::webhook_prefs::add_to(&page, &dialog, service);

    // ---------- Cloud accounts (OAuth) ----------
    let cloud = adw::PreferencesPage::builder()
        .name("cloud")
        .title(tr("Cloud accounts"))
        .icon_name("network-workgroup-symbolic")
        .build();
    dialog.add(&cloud);
    let google = adw::PreferencesGroup::builder()
        .title("Google")
        .description(tr(
            "Client ID of a “Desktop app” OAuth application in Google Cloud, with the Gmail \
                API enabled. Empty: the one built into this version, if any.",
        ))
        .build();
    let g_id = adw::EntryRow::builder()
        .title("Client ID")
        .text(loaded.oauth.google.client_id.as_str())
        .build()
        .with_icon("application-certificate-symbolic");
    let g_secret = adw::PasswordEntryRow::builder()
        .title("Client secret")
        .text(loaded.oauth.google.client_secret.as_str())
        .build()
        .with_icon("dialog-password-symbolic");
    google.add(&g_id);
    google.add(&g_secret);
    cloud.add(&google);
    let microsoft = adw::PreferencesGroup::builder()
        .title("Microsoft")
        .description(tr(
            "Client ID (Application ID) of a Microsoft Entra app registered as a public \
                client, with redirect http://localhost and permissions IMAP.AccessAsUser.All, \
                SMTP.Send, offline_access and MailboxSettings.ReadWrite (Graph).",
        ))
        .build();
    let m_id = adw::EntryRow::builder()
        .title("Client ID")
        .text(loaded.oauth.microsoft.client_id.as_str())
        .build()
        .with_icon("application-certificate-symbolic");
    microsoft.add(&m_id);
    cloud.add(&microsoft);

    crate::crypto_prefs::page(&dialog, service);
    let labels = crate::labels::page(&dialog, service, &loaded);
    let feeds = crate::feeds_prefs::page(&dialog, &loaded);
    let import = crate::importer::page(&dialog, service, &loaded);
    let sending = crate::send_later::page(&dialog, service, &loaded);
    let storage = crate::storage_prefs::StoragePrefs::build(&dialog, service, &loaded);
    crate::device_sync::page(&dialog, service);
    let translation = crate::translation_prefs::TranslationPrefs::build(&dialog, service, &loaded);
    let backup = crate::backup_prefs::BackupPrefs::build(&dialog, service, &loaded);
    // After the pages it adds groups to.
    let general = General::build(
        &dialog,
        &loaded,
        service,
        &[&notifications.background, &notifications.badge],
    );
    dialog.ready(open);

    // Saved on going to another window and on closing, only if something changed.
    {
        let (w, svc) = (window.clone(), service.clone());
        let saved = RefCell::new(loaded);
        dialog.connect_left(move |closing| {
            let loaded = saved.borrow().clone();
            let mut c: Config = loaded.clone();
            c.api.enabled = enabled.is_active();
            c.api.network = network.is_active();
            c.api.port = port.value() as u16;
            match bind.text().trim().parse::<IpAddr>() {
                Ok(ip) => c.api.bind = ip,
                // It may be half written.
                Err(_) if !closing => return,
                Err(_) => {
                    return error_dialog(
                        &w,
                        tr("The network address is not valid; it has not been saved."),
                    );
                }
            }
            c.oauth.google.client_id = g_id.text().trim().to_string();
            c.oauth.google.client_secret = g_secret.text().trim().to_string();
            c.oauth.microsoft.client_id = m_id.text().trim().to_string();
            general.apply(&mut c);
            labels.apply(&mut c);
            import.apply(&mut c);
            notifications.apply(&mut c);
            appearance.apply(&mut c);
            keyboard.apply(&mut c);
            task_prefs.apply(&mut c);
            note_prefs.apply(&mut c);
            feeds.apply(&mut c);
            sending.apply(&mut c);
            storage.apply(&mut c);
            backup.apply(&mut c);
            translation.apply(&mut c);
            storage.save_secret();
            translation.save_keys();
            if c == loaded {
                return;
            }
            // Everything takes effect right away except the API, which applies on restart.
            // Only what was changed here: something may have arrived from another device meanwhile.
            let result = svc.change_settings(|now| Ok(rebase_settings(&loaded, &c, now)));
            // List and sidebar (labels, virtual folders) with the new settings.
            crate::labels::refresh_mail();
            crate::mail_view::refresh_layout();
            crate::calendar_view::refresh_open();
            match result {
                Ok(_) => _ = saved.replace(c),
                Err(e) => error_dialog(&w, &trf!("Could not save the configuration: {e}", e = e)),
            }
        });
    }

    dialog.show_over(window);
}

/// CalDAV/CardDAV accounts: list (sync, remove) and adding.
fn dav_groups(page: &adw::PreferencesPage, dialog: &PrefsDialog, service: &Arc<Service>) {
    let accounts = adw::PreferencesGroup::builder()
        .title(tr("CalDAV/CardDAV accounts"))
        .description(tr(
            "Nextcloud, Radicale, Fastmail, iCloud (with an app password)… They sync both \
                ways.",
        ))
        .build();
    page.add(&accounts);
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    accounts.add(&list);
    let google = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .margin_top(12)
        .build();
    accounts.add(&google);
    let list = DavLists { accounts: list, google };
    refresh_dav(&list, service, dialog);

    let add = adw::PreferencesGroup::builder().title(tr("Add account")).build();
    page.add(&add);
    let name = adw::EntryRow::builder()
        .title(tr("Name (optional)"))
        .build()
        .with_icon("text-x-generic-symbolic");
    let url = adw::EntryRow::builder()
        .title(tr("Server address"))
        .build()
        .with_icon("network-server-symbolic");
    url.set_input_purpose(gtk::InputPurpose::Url);
    let user =
        adw::EntryRow::builder().title(tr("Username")).build().with_icon("avatar-default-symbolic");
    let password = adw::PasswordEntryRow::builder()
        .title(tr("Password"))
        .build()
        .with_icon("dialog-password-symbolic");
    for r in [&name, &url, &user] {
        add.add(r);
    }
    add.add(&password);
    let button = gtk::Button::builder()
        .label(tr("Add and sync"))
        .css_classes(["suggested-action", "pill"])
        .halign(gtk::Align::Center)
        .margin_top(12)
        .build();
    add.add(&button);
    let (svc, d, list2) = (service.clone(), dialog.clone(), list.clone());
    button.connect_clicked(move |b| {
        let (n, u, us, pw) = (
            name.text().trim().to_string(),
            url.text().trim().to_string(),
            user.text().trim().to_string(),
            password.text().to_string(),
        );
        if u.is_empty() || us.is_empty() {
            d.add_toast(adw::Toast::new(tr("Enter the address and the username")));
            return;
        }
        b.set_sensitive(false);
        b.set_label(tr("Connecting…"));
        let (svc, d, list, b) = (svc.clone(), d.clone(), list2.clone(), b.clone());
        let fields = (name.clone(), url.clone(), user.clone(), password.clone());
        gtk::glib::spawn_future_local(async move {
            let s2 = svc.clone();
            let r = crate::run_bg(async move { s2.add_dav_account(&n, &u, &us, &pw).await }).await;
            b.set_sensitive(true);
            b.set_label(tr("Add and sync"));
            match r {
                Ok((acc, rep)) => {
                    fields.0.set_text("");
                    fields.1.set_text("");
                    fields.2.set_text("");
                    fields.3.set_text("");
                    refresh_dav(&list, &svc, &d);
                    d.add_toast(adw::Toast::new(&trf!(
                        "“{}” added: {} events and contacts",
                        acc.name,
                        rep.downloaded
                    )));
                }
                Err(e) => d.add_toast(adw::Toast::new(&trf!("Could not add: {e}", e = e))),
            }
        });
    });
}

/// Lists on the page: DAV accounts and unlinked Google or Microsoft accounts.
#[derive(Clone)]
struct DavLists {
    accounts: gtk::ListBox,
    google: gtk::ListBox,
}

/// Google or Microsoft mail accounts whose calendar is not linked yet.
fn refresh_google(lists: &DavLists, service: &Arc<Service>, dialog: &PrefsDialog) {
    let list = &lists.google;
    list.remove_all();
    let linked: Vec<i64> = service
        .dav_accounts()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|a| a.mail_account_id)
        .collect();
    let google: Vec<_> = service
        .store()
        .accounts()
        .unwrap_or_default()
        .into_iter()
        .filter(|a| matches!(a.auth, AuthMethod::OAuth { .. }))
        .filter(|a| !linked.contains(&a.id))
        .collect();
    list.set_visible(!google.is_empty());
    for a in google {
        let what = match a.auth {
            AuthMethod::OAuth { provider: OAuthProvider::Microsoft } => {
                tr("Microsoft 365 Calendar and Contacts, with the same sign-in as mail")
            }
            _ => tr("Google Calendar and Contacts, with the same sign-in as mail"),
        };
        let row = adw::ActionRow::builder()
            .title(a.email.as_str())
            .subtitle(what)
            .build()
            .with_icon("x-office-calendar-symbolic");
        let link = gtk::Button::builder()
            .label(tr("Link"))
            .valign(gtk::Align::Center)
            .css_classes(["suggested-action"])
            .build();
        let (svc, lists, d, id) = (service.clone(), lists.clone(), dialog.clone(), a.id);
        link.connect_clicked(move |b| {
            b.set_sensitive(false);
            b.set_label(tr("Linking…"));
            let (svc, lists, d, b) = (svc.clone(), lists.clone(), d.clone(), b.clone());
            gtk::glib::spawn_future_local(async move {
                let s2 = svc.clone();
                let r = crate::run_bg(async move { s2.link_cloud(id).await }).await;
                b.set_sensitive(true);
                b.set_label(tr("Link"));
                let msg = match r {
                    Ok((_, rep)) => trf!("Linked: {} events and contacts", rep.downloaded),
                    Err(e) => trf!("Could not link: {e}", e = e),
                };
                refresh_dav(&lists, &svc, &d);
                d.add_toast(adw::Toast::new(&msg));
            });
        });
        row.add_suffix(&link);
        list.append(&row);
    }
}

fn refresh_dav(lists: &DavLists, service: &Arc<Service>, dialog: &PrefsDialog) {
    refresh_google(lists, service, dialog);
    let list = &lists.accounts;
    list.remove_all();
    let accounts = service.dav_accounts().unwrap_or_default();
    if accounts.is_empty() {
        list.append(
            &adw::ActionRow::builder()
                .title(tr("No accounts"))
                .subtitle(tr("Calendars and contacts are stored on this computer only."))
                .build()
                .with_icon("dialog-information-symbolic"),
        );
    }
    for a in accounts {
        let last = a.last_sync.as_deref().map(fmt_date).unwrap_or_else(|| tr("never").into());
        let row = adw::ActionRow::builder()
            .title(a.name.as_str())
            .subtitle(trf!("{} · Last sync: {last}", last = last, a.username))
            .build()
            .with_icon("x-office-calendar-symbolic");
        let sync = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text(tr("Sync now"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Remove (deletes nothing on the server)"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        {
            let (svc, list, d, id) = (service.clone(), lists.clone(), dialog.clone(), a.id);
            sync.connect_clicked(move |b| {
                b.set_sensitive(false);
                let (svc, list, d, b) = (svc.clone(), list.clone(), d.clone(), b.clone());
                gtk::glib::spawn_future_local(async move {
                    let s2 = svc.clone();
                    let r = crate::run_bg(async move { s2.sync_dav(id).await }).await;
                    b.set_sensitive(true);
                    crate::conflicts::refresh(&svc);
                    let msg = match r {
                        Ok(r) => trf!(
                            "Synced: {} downloaded, {} uploaded, {} deleted",
                            r.downloaded,
                            r.uploaded,
                            r.deleted
                        ),
                        Err(e) => format!("Error: {e}"),
                    };
                    refresh_dav(&list, &svc, &d);
                    d.add_toast(adw::Toast::new(&msg));
                });
            });
        }
        {
            let (svc, list, d, id) = (service.clone(), lists.clone(), dialog.clone(), a.id);
            let name = a.name.clone();
            remove.connect_clicked(move |_| {
                let alert = adw::AlertDialog::builder()
                    .heading(trf!("Remove “{name}”?", name = name))
                    .body(tr("Its calendars and contacts are deleted from this computer. Nothing \
                        changes on the server."))
                    .build();
                alert.add_responses(&[("cancel", tr("Cancel")), ("remove", tr("Remove"))]);
                alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
                let (svc, list, d2) = (svc.clone(), list.clone(), d.clone());
                alert.connect_response(Some("remove"), move |_, _| {
                    let (svc, list, d2) = (svc.clone(), list.clone(), d2.clone());
                    gtk::glib::spawn_future_local(async move {
                        let s2 = svc.clone();
                        if let Err(e) =
                            crate::run_bg(async move { s2.remove_dav_account(id).await }).await
                        {
                            d2.add_toast(adw::Toast::new(&trf!("Could not remove: {e}", e = e)));
                        }
                        refresh_dav(&list, &svc, &d2);
                    });
                });
                alert.present(Some(&d));
            });
        }
        row.add_suffix(&sync);
        row.add_suffix(&remove);
        list.append(&row);
    }
}

/// Pages of general, mail and calendar settings, and the groups they add to other pages.
/// Everything applies when Preferences closes, without restarting.
struct General {
    mail_sync: adw::SpinRow,
    idle: adw::SwitchRow,
    page_size: adw::SpinRow,
    mark_read: adw::SwitchRow,
    prefer_html: adw::SwitchRow,
    remote_images: adw::SwitchRow,
    phishing: adw::SwitchRow,
    dangerous_sites: adw::SwitchRow,
    after_removing: adw::ComboRow,
    autosave: adw::SpinRow,
    suggestions: adw::SpinRow,
    user_agent: adw::SwitchRow,
    format: adw::ComboRow,
    keep_original_format: adw::SwitchRow,
    cal_sync: adw::SpinRow,
    conflicts: adw::ComboRow,
    cal_instant: adw::SwitchRow,
    agenda_days: adw::SpinRow,
    week_start: adw::ComboRow,
    day_start: adw::SpinRow,
    repeat_days: adw::SpinRow,
    threads: crate::thread_prefs::ThreadPrefs,
    spam_enabled: adw::SwitchRow,
    spam_threshold: adw::SpinRow,
    spam_min: adw::SpinRow,
    spam_server: adw::SwitchRow,
    spam_read: adw::SwitchRow,
    archive: crate::archive_prefs::ArchivePrefs,
    layout: adw::ComboRow,
    avatars: adw::SwitchRow,
    attachment_reminder: crate::attachment_reminder::ReminderPrefs,
    receipts: crate::receipts::ReceiptPrefs,
    snooze: crate::snooze::Prefs,
    spelling: crate::spelling_prefs::SpellingPrefs,
}

fn spin(title: &str, subtitle: &str, min: f64, max: f64, step: f64, value: u32) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(min, max, step);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_value(f64::from(value));
    row
}

fn format_row(current: ComposeFormat) -> adw::ComboRow {
    let row = adw::ComboRow::builder()
        .title(tr("Format of messages"))
        .subtitle(tr("Plain text hides the formatting bar"))
        .model(&gtk::StringList::new(&ComposeFormat::ALL.map(ComposeFormat::label)))
        .build();
    let selected = ComposeFormat::ALL.iter().position(|f| *f == current);
    row.set_selected(selected.unwrap_or(0) as u32);
    row
}

fn switch(title: &str, subtitle: &str, active: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build()
}

impl General {
    fn build(
        dialog: &PrefsDialog,
        c: &Config,
        service: &Arc<Service>,
        background: &[&adw::SwitchRow; 2],
    ) -> Self {
        let g = Self {
            mail_sync: spin(
                tr("Sync every (minutes)"),
                tr("0: only with the button"),
                0.0,
                1440.0,
                1.0,
                c.mail.sync_minutes,
            )
            .with_icon("view-refresh-symbolic"),
            idle: switch(
                tr("Instant new mail"),
                tr(
                    "Keeps the inbox open (IMAP IDLE) and looks at the other folders every minute. \
                    Takes effect on restart.",
                ),
                c.mail.idle,
            )
            .with_icon("mail-send-receive-symbolic"),
            page_size: spin(
                tr("Messages per list"),
                tr("In each folder and in searches"),
                50.0,
                5000.0,
                50.0,
                c.mail.page_size,
            )
            .with_icon("view-list-symbolic"),
            mark_read: switch(tr("Mark as read when opened"), "", c.reading.mark_read_on_open)
                .with_icon("mail-read-symbolic"),
            prefer_html: switch(
                tr("Show the HTML version"),
                tr("Otherwise the text is shown, when there is any"),
                c.reading.prefer_html,
            )
            .with_icon("web-browser-symbolic"),
            remote_images: switch(
                tr("Load remote images"),
                tr("The sender can tell that you opened the message"),
                c.reading.remote_images,
            )
            .with_icon("image-x-generic-symbolic"),
            phishing: switch(
                tr("Warn about phishing and forged senders"),
                tr("Checked on this computer, without sending anything"),
                c.reading.phishing_warnings,
            )
            .with_icon("dialog-warning-symbolic"),
            dangerous_sites: switch(
                tr("Mark links to dangerous sites"),
                tr("Downloads a list once a day. Your links are not sent anywhere"),
                c.reading.dangerous_sites,
            )
            .with_icon("security-low-symbolic"),
            after_removing: {
                let names = AfterRemoving::ALL.map(AfterRemoving::label);
                let row = adw::ComboRow::builder()
                    .title(tr("After deleting a message"))
                    .subtitle(tr("Also after archiving, moving or snoozing it"))
                    .model(&gtk::StringList::new(&names))
                    .build()
                    .with_icon("user-trash-symbolic");
                let pos = AfterRemoving::ALL.iter().position(|a| *a == c.reading.after_removing);
                row.set_selected(pos.unwrap_or(0) as u32);
                row
            },
            autosave: spin(
                tr("Save draft every (seconds)"),
                tr("0: only on close"),
                0.0,
                600.0,
                5.0,
                c.compose.autosave_seconds,
            )
            .with_icon("document-save-symbolic"),
            suggestions: spin(
                tr("Suggested contacts"),
                tr("While typing recipients"),
                1.0,
                20.0,
                1.0,
                c.compose.suggestions,
            )
            .with_icon("system-users-symbolic"),
            user_agent: switch(
                tr("Identify Rustlook in sent mail"),
                tr("Recipients can see the program and its version in the message source"),
                c.compose.user_agent,
            )
            .with_icon("help-about-symbolic"),
            format: format_row(c.compose.format).with_icon("format-text-rich-symbolic"),
            keep_original_format: switch(
                tr("Keep the original's formatting"),
                tr("When replying and forwarding, except in plain text"),
                c.compose.keep_original_format,
            )
            .with_icon("mail-reply-sender-symbolic"),
            cal_sync: spin(
                tr("Sync every (minutes)"),
                tr("CalDAV/CardDAV, Google and Microsoft accounts. 0: only with the button"),
                0.0,
                1440.0,
                1.0,
                c.calendar.sync_minutes,
            )
            .with_icon("view-refresh-symbolic"),
            conflicts: crate::conflicts::policy_row(c),
            cal_instant: switch(
                tr("Instant calendar and contacts"),
                tr("Uploads your changes at once and asks the servers every minute"),
                c.calendar.instant,
            )
            .with_icon("mail-send-receive-symbolic"),
            agenda_days: spin(
                tr("Days in the agenda"),
                tr("Starting from the chosen day"),
                1.0,
                60.0,
                1.0,
                c.calendar.agenda_days,
            )
            .with_icon("x-office-calendar-symbolic"),
            week_start: {
                let names = WeekStart::ALL.map(|w| crate::calendar_view::weekday_name(w.weekday()));
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let row = adw::ComboRow::builder()
                    .title(tr("The week starts on"))
                    .subtitle(tr("In the week view of the calendar"))
                    .model(&gtk::StringList::new(&names))
                    .build()
                    .with_icon("view-grid-symbolic");
                let pos = WeekStart::ALL.iter().position(|w| *w == c.calendar.week_start);
                row.set_selected(pos.unwrap_or(0) as u32);
                row
            },
            day_start: spin(
                tr("First hour in view"),
                tr("In the day and week views. Earlier hours are above, by scrolling"),
                0.0,
                23.0,
                1.0,
                c.calendar.day_start_hour,
            )
            .with_icon("preferences-system-time-symbolic"),
            repeat_days: spin(
                tr("Do not reply again to the same sender for (days)"),
                tr("Auto-reply on IMAP accounts"),
                1.0,
                60.0,
                1.0,
                c.autoreply.repeat_days,
            )
            .with_icon("mail-replied-symbolic"),
            threads: crate::thread_prefs::ThreadPrefs::new(c),
            spam_enabled: switch(
                tr("Set junk mail aside"),
                tr("Checks new mail in the inbox and moves it to Junk"),
                c.spam.enabled,
            )
            .with_icon("mail-mark-junk-symbolic"),
            spam_threshold: spin(
                tr("Strictness (%)"),
                tr("Score from which a message is spam. Higher: fewer false positives"),
                50.0,
                99.0,
                1.0,
                c.spam.threshold,
            )
            .with_icon("security-high-symbolic"),
            spam_min: spin(
                tr("Learn before deciding"),
                tr("Messages of each kind (spam and good) that must be marked first"),
                1.0,
                1000.0,
                1.0,
                c.spam.min_trained,
            )
            .with_icon("emoji-objects-symbolic"),
            spam_server: switch(
                tr("Trust the server"),
                tr("If the server already marks it as spam (X-Spam-Flag)"),
                c.spam.trust_server,
            )
            .with_icon("network-server-symbolic"),
            spam_read: switch(tr("Mark it as read"), "", c.spam.mark_read)
                .with_icon("mail-read-symbolic"),
            archive: crate::archive_prefs::ArchivePrefs::new(&c.archive, service),
            layout: {
                let names: Vec<&str> = Layout::ALL.iter().map(|l| l.label()).collect();
                let row = adw::ComboRow::builder()
                    .title(tr("Pane layout"))
                    .subtitle(tr(
                        "Classic: list on top and message below. Wide: full-width message, below \
                        folders and list. Vertical: three columns.",
                    ))
                    .model(&gtk::StringList::new(&names))
                    .build()
                    .with_icon("view-dual-symbolic");
                let pos = Layout::ALL.iter().position(|l| *l == c.view.layout).unwrap_or(0);
                row.set_selected(pos as u32);
                row
            },
            avatars: switch(
                tr("Pictures of people"),
                tr("Those of your contacts and those that come in the message. They are not \
                    looked up on the internet."),
                c.view.avatars,
            )
            .with_icon("avatar-default-symbolic"),
            attachment_reminder: crate::attachment_reminder::ReminderPrefs::new(&c.compose),
            receipts: crate::receipts::ReceiptPrefs::new(c),
            snooze: crate::snooze::Prefs::new(c),
            spelling: crate::spelling_prefs::SpellingPrefs::build(c),
        };
        let new_page = |name: &str, title: &str, icon: &str| {
            let page = adw::PreferencesPage::builder().name(name).title(title).icon_name(icon);
            let page = page.build();
            dialog.add(&page);
            page
        };
        let group = |page: &adw::PreferencesPage, title: &str, rows: &[&gtk::Widget]| {
            let gr = adw::PreferencesGroup::builder().title(title).build();
            for r in rows {
                gr.add(*r);
            }
            page.add(&gr);
        };

        let page = new_page("general", tr("General"), "preferences-system-symbolic");
        group(
            &page,
            tr("System"),
            &[
                crate::default_mail::row().upcast_ref(),
                background[0].upcast_ref(),
                background[1].upcast_ref(),
            ],
        );
        if let Some(page) = dialog.page("appearance") {
            let panes = pane_sizes_row(service);
            group(
                &page,
                tr("Layout"),
                &[g.layout.upcast_ref(), panes.upcast_ref(), g.avatars.upcast_ref()],
            );
        }

        let page = new_page("reading", tr("Receiving and reading"), "mail-unread-symbolic");
        group(
            &page,
            tr("Receiving"),
            &[g.mail_sync.upcast_ref(), g.idle.upcast_ref(), g.page_size.upcast_ref()],
        );
        group(
            &page,
            tr("Reading"),
            &[
                g.mark_read.upcast_ref(),
                g.prefer_html.upcast_ref(),
                g.remote_images.upcast_ref(),
                g.after_removing.upcast_ref(),
            ],
        );
        group(&page, tr("Security"), &[g.phishing.upcast_ref(), g.dangerous_sites.upcast_ref()]);
        page.add(&g.threads.group);
        page.add(&g.snooze.group);

        let page = new_page("composing", tr("Composing"), "document-edit-symbolic");
        group(
            &page,
            tr("Messages"),
            &[
                g.format.upcast_ref(),
                g.keep_original_format.upcast_ref(),
                g.autosave.upcast_ref(),
                g.suggestions.upcast_ref(),
                g.user_agent.upcast_ref(),
            ],
        );
        page.add(&g.spelling.group);
        page.add(&g.attachment_reminder.group);
        if let Some(page) = dialog.page("sending") {
            page.add(&g.receipts.group);
            group(&page, tr("Auto-reply"), &[g.repeat_days.upcast_ref()]);
        }

        let page = new_page("calendar", tr("Calendars and contacts"), "x-office-calendar-symbolic");
        group(
            &page,
            tr("Calendar"),
            &[g.agenda_days.upcast_ref(), g.week_start.upcast_ref(), g.day_start.upcast_ref()],
        );
        group(
            &page,
            tr("Syncing"),
            &[g.cal_sync.upcast_ref(), g.cal_instant.upcast_ref(), g.conflicts.upcast_ref()],
        );
        dav_groups(&page, dialog, service);

        let page = new_page("junk", tr("Junk"), "mail-mark-junk-symbolic");
        {
            let gr = adw::PreferencesGroup::builder()
                .description(tr("Learns from “Spam” and “Not spam”, and from what you move to \
                    or from Junk. Mail from your contacts is never set aside."))
                .build();
            for r in [
                g.spam_enabled.upcast_ref::<gtk::Widget>(),
                g.spam_threshold.upcast_ref(),
                g.spam_min.upcast_ref(),
                g.spam_server.upcast_ref(),
                g.spam_read.upcast_ref(),
            ] {
                gr.add(r);
            }
            let learned = |svc: &Service| match svc.spam_stats() {
                Ok(t) => trf!("Learned: {} spam and {} good", t.spam, t.ham),
                Err(_) => String::new(),
            };
            let stats = adw::ActionRow::builder()
                .title(learned(service))
                .build()
                .with_icon("dialog-information-symbolic");
            let reset = gtk::Button::builder()
                .label(tr("Forget what was learned"))
                .valign(gtk::Align::Center)
                .css_classes(["destructive-action"])
                .build();
            let (svc, row, d) = (service.clone(), stats.clone(), dialog.clone());
            reset.connect_clicked(move |_| {
                let alert = adw::AlertDialog::new(
                    Some(tr("Forget what was learned?")),
                    Some(tr(
                        "The filter will start from scratch and set nothing aside until you mark \
                        messages again.",
                    )),
                );
                alert.add_responses(&[("cancel", tr("Cancel")), ("reset", tr("Forget"))]);
                alert.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
                let (svc, row) = (svc.clone(), row.clone());
                alert.connect_response(None, move |_, r| {
                    if r == "reset" && svc.spam_reset().is_ok() {
                        row.set_title(&learned(&svc));
                    }
                });
                alert.present(Some(&d));
            });
            stats.add_suffix(&reset);
            gr.add(&stats);
            page.add(&gr);
            let deps = [
                g.spam_threshold.clone().upcast::<gtk::Widget>(),
                g.spam_min.clone().upcast(),
                g.spam_server.clone().upcast(),
                g.spam_read.clone().upcast(),
            ];
            for d in &deps {
                d.set_sensitive(c.spam.enabled);
            }
            g.spam_enabled.connect_active_notify(move |s| {
                for d in &deps {
                    d.set_sensitive(s.is_active());
                }
            });
        }
        let page = new_page("archive", tr("Archive"), "folder-symbolic");
        g.archive.attach(&page, service);
        g
    }

    fn apply(&self, c: &mut Config) {
        let n = |s: &adw::SpinRow| s.value() as u32;
        c.mail.sync_minutes = n(&self.mail_sync);
        c.mail.idle = self.idle.is_active();
        c.mail.page_size = n(&self.page_size);
        c.reading.mark_read_on_open = self.mark_read.is_active();
        c.reading.prefer_html = self.prefer_html.is_active();
        c.reading.remote_images = self.remote_images.is_active();
        c.reading.phishing_warnings = self.phishing.is_active();
        c.reading.dangerous_sites = self.dangerous_sites.is_active();
        c.reading.after_removing = AfterRemoving::ALL
            .get(self.after_removing.selected() as usize)
            .copied()
            .unwrap_or_default();
        c.compose.autosave_seconds = n(&self.autosave);
        c.compose.suggestions = n(&self.suggestions);
        c.compose.user_agent = self.user_agent.is_active();
        self.attachment_reminder.apply(&mut c.compose);
        self.receipts.apply(c);
        let format = ComposeFormat::ALL.get(self.format.selected() as usize);
        c.compose.format = format.copied().unwrap_or_default();
        c.compose.keep_original_format = self.keep_original_format.is_active();
        c.calendar.sync_minutes = n(&self.cal_sync);
        c.calendar.conflicts = crate::conflicts::policy(&self.conflicts);
        c.calendar.instant = self.cal_instant.is_active();
        c.calendar.agenda_days = n(&self.agenda_days);
        if let Some(w) = WeekStart::ALL.get(self.week_start.selected() as usize) {
            c.calendar.week_start = *w;
        }
        c.calendar.day_start_hour = n(&self.day_start);
        c.autoreply.repeat_days = n(&self.repeat_days);
        self.threads.apply(c);
        self.snooze.apply(c);
        c.spam.enabled = self.spam_enabled.is_active();
        c.spam.threshold = n(&self.spam_threshold);
        c.spam.min_trained = n(&self.spam_min);
        c.spam.trust_server = self.spam_server.is_active();
        c.spam.mark_read = self.spam_read.is_active();
        self.archive.apply(c);
        if let Some(l) = Layout::ALL.get(self.layout.selected() as usize) {
            c.view.layout = *l;
        }
        c.view.avatars = self.avatars.is_active();
        self.spelling.apply(c);
    }
}

/// Undoes what was changed by dragging the dividers of the mail view.
fn pane_sizes_row(service: &Arc<Service>) -> adw::ActionRow {
    let v = service.settings().view;
    let button = gtk::Button::builder()
        .label(tr("Restore"))
        .valign(gtk::Align::Center)
        .sensitive((v.folders_width, v.list_width, v.list_height) != (0, 0, 0))
        .build();
    let row = adw::ActionRow::builder()
        .title(tr("Pane sizes"))
        .subtitle(tr("Drag the dividers between folders, list and message to change them."))
        .build()
        .with_icon("object-flip-horizontal-symbolic");
    row.add_suffix(&button);
    let service = service.clone();
    button.connect_clicked(move |b| {
        let saved = service.change_settings(|c| {
            let mut c = c.clone();
            (c.view.folders_width, c.view.list_width, c.view.list_height) = (0, 0, 0);
            Ok(c)
        });
        match saved {
            Ok(_) => {
                b.set_sensitive(false);
                crate::mail_view::refresh_layout();
            }
            Err(e) => {
                error_dialog(b, &trf!("Could not save the configuration: {e}", e = e));
            }
        }
    });
    row
}

fn refresh_tokens(list: &gtk::ListBox, service: &Arc<Service>) {
    list.remove_all();
    let tokens = service.store().api_tokens().unwrap_or_default();
    if tokens.is_empty() {
        list.append(
            &adw::ActionRow::builder()
                .title(tr("No tokens"))
                .subtitle(tr("In network mode the API does not respond until you create one."))
                .build()
                .with_icon("dialog-information-symbolic"),
        );
    }
    for t in tokens {
        let used = t.last_used_at.as_deref().map(fmt_date).unwrap_or_else(|| tr("never").into());
        let row = adw::ActionRow::builder()
            .title(t.name.as_str())
            .subtitle(trf!("Created: {} · Last used: {used}", used = used, fmt_date(&t.created_at)))
            .build()
            .with_icon("dialog-password-symbolic");
        let revoke = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Revoke"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (svc, list2, id) = (service.clone(), list.clone(), t.id);
        revoke.connect_clicked(move |_| {
            let _ = svc.store().delete_api_token(id);
            refresh_tokens(&list2, &svc);
        });
        row.add_suffix(&revoke);
        list.append(&row);
    }
}

/// Shows the token only once, with a copy button.
fn show_token(parent: &PrefsDialog, name: &str, token: &str) {
    let label = gtk::Label::builder()
        .label(token)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::Char)
        .css_classes(["monospace", "card"])
        .margin_top(6)
        .build();
    let alert = adw::AlertDialog::builder()
        .heading(trf!("Token “{name}” created", name = name))
        .body(tr("Copy it now: it will not be shown again."))
        .extra_child(&label)
        .build();
    alert.add_responses(&[("copy", tr("Copy")), ("close", tr("Close"))]);
    alert.set_response_appearance("copy", adw::ResponseAppearance::Suggested);
    let token = token.to_string();
    alert.connect_response(Some("copy"), move |a, _| a.clipboard().set_text(&token));
    alert.present(Some(parent));
}

fn error_dialog(window: &impl IsA<gtk::Widget>, msg: &str) {
    let alert = adw::AlertDialog::builder().heading(tr("Preferences")).body(msg).build();
    alert.add_response("ok", tr("OK"));
    alert.present(Some(window));
}

/// RFC 3339 date in local time, or as is if it is not understood.
fn fmt_date(s: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string())
        .unwrap_or_else(|_| s.to_string())
}
