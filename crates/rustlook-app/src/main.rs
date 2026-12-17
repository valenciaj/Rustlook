// SPDX-License-Identifier: GPL-3.0-or-later
//! Aplicación de escritorio GTK4/libadwaita.
//!
//! Al arrancar abre la base de datos cifrada (clave en el llavero), lanza la API
//! local en segundo plano y, si no hay cuentas, muestra el alta de cuenta.

mod account_dialog;

use adw::prelude::*;
use rustlook_core::config::ApiConfig;
use rustlook_service::Service;
use std::future::Future;
use std::sync::{Arc, LazyLock};

const APP_ID: &str = "io.github.valenciaj.Rustlook";

/// Runtime de tokio para red, llavero y API. La UI vive en el hilo de GTK.
static RUNTIME: LazyLock<tokio::runtime::Runtime> =
    LazyLock::new(|| tokio::runtime::Runtime::new().expect("no se pudo crear el runtime de tokio"));

/// Ejecuta `fut` en tokio y devuelve su resultado al hilo de GTK.
pub fn run_bg<F>(fut: F) -> impl Future<Output = F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let handle = RUNTIME.spawn(fut);
    async move { handle.await.expect("tarea de fondo abortada") }
}

fn main() -> gtk::glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(|app| {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Rustlook")
            .default_width(1200)
            .default_height(800)
            .content(&status_page("Abriendo…", "Desbloqueando el llavero y la base de datos."))
            .build();
        window.present();
        gtk::glib::spawn_future_local(start(window));
    });
    app.run()
}

async fn open_service() -> Result<Arc<Service>, String> {
    run_bg(async {
        let secrets = rustlook_secrets::Keyring::new().await.map_err(|e| e.to_string())?;
        let dir = rustlook_service::default_data_dir().map_err(|e| e.to_string())?;
        let svc = Service::open(&dir, Arc::new(secrets)).await.map_err(|e| e.to_string())?;
        Ok(Arc::new(svc))
    })
    .await
}

async fn start(window: adw::ApplicationWindow) {
    let service = match open_service().await {
        Ok(s) => s,
        Err(e) => {
            window.set_content(Some(&status_page("No se pudo abrir Rustlook", &e)));
            return;
        }
    };

    let config = ApiConfig::default();
    if config.enabled {
        let svc = service.clone();
        RUNTIME.spawn(async move {
            if let Err(e) = rustlook_api::serve(&config, svc).await {
                tracing::error!(error = %e, "la API REST no pudo arrancar");
            }
        });
    }

    show_main(&window, &service);
}

/// Muestra la ventana principal, o el alta de cuenta si aún no hay ninguna.
pub fn show_main(window: &adw::ApplicationWindow, service: &Arc<Service>) {
    let accounts = service.store().accounts().unwrap_or_default();
    let Some(account) = accounts.first() else {
        let button = gtk::Button::builder()
            .label("Añadir cuenta")
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .build();
        let page = adw::StatusPage::builder()
            .icon_name("mail-unread-symbolic")
            .title("Bienvenido a Rustlook")
            .description("Añade una cuenta IMAP/SMTP para empezar.")
            .child(&button)
            .build();
        let (w, s) = (window.clone(), service.clone());
        button.connect_clicked(move |_| account_dialog::present(&w, &s));
        window.set_content(Some(&with_header(&page)));
        return;
    };

    let folders = adw::NavigationPage::builder()
        .title(account.email.as_str())
        .child(&with_header(
            &adw::StatusPage::builder()
                .title("Sin carpetas")
                .description("La sincronización IMAP llegará en el próximo paso.")
                .build(),
        ))
        .build();
    let list = adw::NavigationPage::builder()
        .title("Bandeja de entrada")
        .child(&status_page("Sin mensajes", ""))
        .build();
    let reader = adw::NavigationPage::builder()
        .title("Mensaje")
        .child(&status_page("Ningún mensaje seleccionado", ""))
        .build();
    let inner = adw::NavigationSplitView::builder().sidebar(&list).content(&reader).build();
    let outer = adw::NavigationSplitView::builder()
        .sidebar(&folders)
        .content(&adw::NavigationPage::builder().title("Rustlook").child(&inner).build())
        .build();
    window.set_content(Some(&outer));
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
