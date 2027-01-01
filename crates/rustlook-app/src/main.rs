// SPDX-License-Identifier: GPL-3.0-or-later
//! GTK4/libadwaita desktop application.
//!
//! At startup it opens the encrypted database (key in the keyring), launches the
//! local API in the background and, if there are no accounts, shows the add-account page.

// Without this, Windows opens a console next to the window. Debug builds keep it for the log.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account_dialog;
mod accounts;
mod aliases;
mod appearance;
mod archive_prefs;
mod attachment_reminder;
mod attachments;
mod avatars;
mod background;
mod backup_prefs;
mod backup_ui;
mod calendar_grid;
mod calendar_layout;
mod calendar_view;
mod cli;
mod compose;
mod conflicts;
mod contact_groups;
mod contacts_view;
mod crypto_prefs;
mod dav_sync;
mod default_mail;
mod device_sync;
mod dialogs;
mod drop_files;
mod duplicates;
mod event_dialog;
mod event_reminders;
mod exporter;
mod feeds_prefs;
mod feeds_view;
mod guests;
mod html_view;
mod icons;
mod importer;
mod invitation_view;
mod key_hint;
mod keyboard_prefs;
mod labels;
mod link_address;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_bundle;
#[cfg(target_os = "macos")]
mod macos_events;
mod mail_view;
mod mailto;
mod menubar;
mod module_rail;
#[cfg(not(target_os = "linux"))]
mod native_web;
mod note_editor;
mod note_prefs;
mod notes_view;
mod notifications;
mod oauth_login;
mod open_attachment;
mod overflow;
mod palette;
mod phishing_view;
mod piece_dialog;
mod pim_files;
mod preferences;
mod prefs_dialog;
mod print;
mod quote_view;
mod receipts;
mod recipients;
mod rich_editor;
mod rules;
mod search_filters;
mod secure_view;
mod send_later;
mod shortcuts;
mod signatures;
mod snippets_menu;
mod snooze;
mod spelling;
mod spelling_prefs;
mod storage_prefs;
mod storage_ui;
mod task_dialog;
mod task_lists;
mod task_prefs;
mod task_relations;
mod tasks_view;
mod thread_prefs;
mod thread_view;
mod translation_bar;
mod translation_prefs;
#[cfg(windows)]
mod tray;
#[cfg(not(target_os = "macos"))]
mod tray_actions;
#[cfg(target_os = "linux")]
mod tray_kde;
mod unread;
mod unsubscribe_bar;
mod webhook_prefs;

use adw::prelude::*;
use rustlook_core::config::Config;
use rustlook_i18n::tr;
use rustlook_service::Service;
use std::future::Future;
use std::sync::{Arc, LazyLock};

pub const APP_ID: &str = "io.github.valenciaj.Rustlook";

/// Tokio runtime for network, keyring and API. The UI lives on the GTK thread.
pub static RUNTIME: LazyLock<tokio::runtime::Runtime> =
    LazyLock::new(|| tokio::runtime::Runtime::new().expect("could not create the tokio runtime"));

/// Runs `fut` on tokio and returns its result to the GTK thread.
pub fn run_bg<F>(fut: F) -> impl Future<Output = F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let handle = RUNTIME.spawn(fut);
    async move { handle.await.expect("background task aborted") }
}

/// Lets the terminal commands write to the terminal they were run from.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: it takes no pointers; it fails harmlessly if there is no parent console.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

fn main() -> gtk::glib::ExitCode {
    #[cfg(target_os = "macos")]
    macos_bundle::init();
    #[cfg(windows)]
    attach_console();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args().collect();
    let link = mailto::from_args(&args);
    if link.is_none()
        && let Some(code) = cli::run(&args)
    {
        return gtk::glib::ExitCode::from(code as u8);
    }
    // KDE shows it in the notifications; without it, the name of the executable.
    #[cfg(target_os = "linux")]
    gtk::glib::set_application_name("Rustlook");
    let app = adw::Application::builder().application_id(APP_ID).build();
    // Needs GTK already initialised: doing it before `startup` makes the app close.
    mailto::install(&app);
    app.connect_startup(|app| {
        #[cfg(target_os = "macos")]
        macos_events::listen();
        if cfg!(target_os = "macos") {
            menubar::install(app);
        }
        #[cfg(windows)]
        tray::install(app);
        #[cfg(target_os = "linux")]
        tray_kde::install();
        gtk::Window::set_default_icon_name(APP_ID);
        // Whatever a crash left behind.
        open_attachment::clean();
        // Theme and font before opening the window, so it does not flicker.
        if let Ok(c) = rustlook_service::config::default_config_path()
            .and_then(|p| rustlook_service::config::load(&p))
        {
            appearance::apply(&c.appearance);
        }
    });
    app.connect_shutdown(|_| open_attachment::clean());
    app.connect_activate(|app| {
        if background::show_open_window(app) {
            return;
        }
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Rustlook")
            .default_width(1200)
            .default_height(800)
            .content(&status_page(tr("Opening…"), tr("Unlocking the keyring and the database.")))
            .build();
        window.present();
        gtk::glib::spawn_future_local(start(window));
    });
    if let Some(link) = link {
        mailto::send(&app, link);
        // Without the link, which GTK would take for a file.
        let code = app.run_with_args(&args[..1]);
        backup_ui::reopen_if_asked();
        return code;
    }
    let code = app.run();
    backup_ui::reopen_if_asked();
    code
}

pub async fn open_service() -> Result<Arc<Service>, String> {
    run_bg(async {
        let secrets = rustlook_secrets::Keyring::new().await.map_err(|e| e.to_string())?;
        let dir = rustlook_service::default_data_dir().map_err(|e| e.to_string())?;
        let svc = Service::open(&dir, Arc::new(secrets)).await.map_err(|e| e.to_string())?;
        Ok(Arc::new(svc))
    })
    .await
}

async fn start(window: adw::ApplicationWindow) {
    let failed = |title: &str, e: &str| {
        let page = adw::StatusPage::builder()
            .title(title)
            .description(gtk::glib::markup_escape_text(e))
            .child(&backup_ui::restore_button())
            .build();
        window.set_content(Some(&with_header(&page)));
    };
    if let Err(e) = backup_ui::finish_restore().await {
        return failed(tr("The backup could not be restored"), &e);
    }
    let service = match open_service().await {
        Ok(s) => s,
        Err(e) => return failed(tr("Could not open Rustlook"), &e),
    };

    let full = match rustlook_service::config::default_config_path()
        .and_then(|p| rustlook_service::config::load(&p))
    {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "invalid configuration; using the default values");
            Config::default()
        }
    };
    service.set_settings(&full);
    if let Ok(path) = rustlook_service::config::default_config_path() {
        service.set_config_file(path);
    }
    spelling::share_sources(&service);
    shortcuts::apply(&full.keyboard);
    let config = full.api;
    if config.network && service.store().api_tokens().map(|t| t.is_empty()).unwrap_or(true) {
        tracing::warn!(
            "API in network mode without tokens: create one with `rustlook token new <name>`"
        );
    }
    if config.enabled {
        let svc = service.clone();
        RUNTIME.spawn(async move {
            if let Err(e) = rustlook_api::serve(&config, svc).await {
                tracing::error!(error = %e, "the REST API could not start");
            }
        });
    }

    RUNTIME.spawn(service.clone().run_webhooks());
    if let Some(app) = window.application() {
        let svc = service.clone();
        app.connect_shutdown(move |_| RUNTIME.block_on(svc.stop_webhooks()));
    }

    install_actions(&window, &service);
    background::install(&window, &service);
    unread::start(&service);
    shortcuts::install(&window);
    backup_ui::start_auto(&service);
    phishing_view::keep_dangerous_sites(&service);
    show_main(&window, &service);
}

/// Main menu actions (app.accounts, app.preferences, app.about).
fn install_actions(window: &adw::ApplicationWindow, service: &Arc<Service>) {
    let Some(app) = window.application() else { return };
    let prefs = gtk::gio::SimpleAction::new("preferences", None);
    let (w, s) = (window.clone(), service.clone());
    prefs.connect_activate(move |_, _| preferences::present(&w, &s));
    app.add_action(&prefs);

    let import = gtk::gio::SimpleAction::new("import", None);
    let (w, s) = (window.clone(), service.clone());
    import.connect_activate(move |_, _| {
        preferences::present_at(&w, &s, Some(importer::PAGE_NAME));
    });
    app.add_action(&import);

    let palette = gtk::gio::SimpleAction::new("palette", None);
    let w = window.clone();
    palette.connect_activate(move |_, _| palette::present(&w));
    app.add_action(&palette);

    let keys = gtk::gio::SimpleAction::new("shortcuts", None);
    let (w, s) = (window.clone(), service.clone());
    keys.connect_activate(move |_, _| {
        preferences::present_at(&w, &s, Some(keyboard_prefs::PAGE_NAME));
    });
    app.add_action(&keys);

    let accounts = gtk::gio::SimpleAction::new("accounts", None);
    let (w, s) = (window.clone(), service.clone());
    accounts.connect_activate(move |_, _| accounts::present(&w, &s));
    app.add_action(&accounts);

    let rules = gtk::gio::SimpleAction::new("rules", None);
    let (w, s) = (window.clone(), service.clone());
    rules.connect_activate(move |_, _| rules::present(&w, &s));
    app.add_action(&rules);

    let scheduled = gtk::gio::SimpleAction::new("scheduled", None);
    let (w, s) = (window.clone(), service.clone());
    scheduled.connect_activate(move |_, _| {
        w.present();
        send_later::present_list(&w, &s);
    });
    app.add_action(&scheduled);

    let about = gtk::gio::SimpleAction::new("about", None);
    let w = window.clone();
    about.connect_activate(move |_, _| {
        adw::AboutDialog::builder()
            .application_name("Rustlook")
            .application_icon(APP_ID)
            .version(env!("CARGO_PKG_VERSION"))
            .developer_name(tr("Rustlook Project"))
            .license_type(gtk::License::Gpl30)
            .website("https://github.com/valenciaj/Rustlook")
            .build()
            .present(Some(&w));
    });
    app.add_action(&about);

    // Clicking a notification brings the window to the front.
    let activate = gtk::gio::SimpleAction::new("activate", None);
    let w = window.clone();
    activate.connect_activate(move |_, _| background::bring_back(&w));
    app.add_action(&activate);
}

/// Shows the main window, or the add-account page if there are none yet.
pub fn show_main(window: &adw::ApplicationWindow, service: &Arc<Service>) {
    let accounts = service.store().accounts().unwrap_or_default();
    if accounts.is_empty() {
        let button = gtk::Button::builder()
            .label(tr("Add account"))
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .build();
        let buttons = gtk::Box::new(gtk::Orientation::Vertical, 12);
        buttons.append(&button);
        buttons.append(&backup_ui::restore_button());
        let page = adw::StatusPage::builder()
            .icon_name("mail-unread-symbolic")
            .title(tr("Welcome to Rustlook"))
            .description(tr("Add a Google, Microsoft or IMAP/SMTP account to get started."))
            .child(&buttons)
            .build();
        let (w, s) = (window.clone(), service.clone());
        button.connect_clicked(move |_| account_dialog::present(&w, &s, None));
        window.set_content(Some(&with_header(&page)));
        return;
    }

    let content = modules(window, service, accounts[0].id);
    window.set_content(Some(&mailto::ready(window, service, &content)));
}

/// Mail, Calendar, Contacts, Tasks, Notes and News, with the switcher in a rail on the left.
fn modules(window: &adw::ApplicationWindow, service: &Arc<Service>, account: i64) -> gtk::Widget {
    // Without `hexpand` a wide window leaves a gap to the right of the window buttons.
    let stack = adw::ViewStack::builder().hexpand(true).build();
    stack.add_titled_with_icon(
        &mail_view::build(service),
        Some("mail"),
        tr("Mail"),
        "mail-unread-symbolic",
    );
    stack.add_titled_with_icon(
        &calendar_view::build(service),
        Some("calendar"),
        tr("Calendar"),
        "x-office-calendar-symbolic",
    );
    let (w, s) = (window.clone(), service.clone());
    let contacts = contacts_view::build(service, move |to| {
        let draft = rustlook_core::OutgoingMessage { to, ..Default::default() };
        compose::present(&w, &s, account, draft, None, |_| {});
    });
    stack.add_titled_with_icon(
        &contacts,
        Some("contacts"),
        tr("Contacts"),
        "x-office-address-book-symbolic",
    );
    stack.add_titled_with_icon(
        &tasks_view::build(service),
        Some("tasks"),
        tr("Tasks"),
        "object-select-symbolic",
    );
    stack.add_titled_with_icon(
        &notes_view::build(service),
        Some("notes"),
        tr("Notes"),
        notes_view::ICON,
    );
    stack.add_titled_with_icon(
        &feeds_view::build(service),
        Some("feeds"),
        tr("News"),
        "application-rss+xml-symbolic",
    );
    dav_sync::start_auto(service);
    tasks_view::start_reminders(service);
    event_reminders::start(service);
    send_later::start_auto(service);
    snooze::start_auto(service);
    storage_ui::start_auto(service);
    device_sync::start_auto(service);
    let view = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    view.append(&module_rail::build(&stack));
    view.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    view.append(&stack);
    let view = key_hint::over(&view);
    shortcuts::on(&view, move |command| {
        if let shortcuts::Command::GoTo(role) = command {
            stack.set_visible_child_name("mail");
            return mail_view::go_to(role);
        }
        let Some(name) = module_rail::page_of(command) else { return false };
        stack.set_visible_child_name(name);
        true
    });
    view
}

fn status_page(title: &str, description: &str) -> gtk::Widget {
    with_header(&adw::StatusPage::builder().title(title).description(description).build())
}

fn with_header(content: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(content));
    view.upcast()
}
