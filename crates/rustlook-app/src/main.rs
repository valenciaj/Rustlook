// SPDX-License-Identifier: GPL-3.0-or-later
//! Aplicación de escritorio. De momento, la ventana principal vacía con el
//! esquema de tres paneles (carpetas, lista, lector); se rellena en próximos PRs.

use adw::prelude::*;

const APP_ID: &str = "io.github.valenciaj.Rustlook";

fn main() -> gtk::glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_window);
    app.run()
}

fn build_window(app: &adw::Application) {
    let folders = adw::NavigationPage::builder()
        .title("Carpetas")
        .child(&placeholder("Sin cuentas", "Añade una cuenta IMAP para empezar."))
        .build();
    let list = adw::NavigationPage::builder()
        .title("Bandeja de entrada")
        .child(&placeholder("Sin mensajes", ""))
        .build();
    let reader = adw::NavigationPage::builder()
        .title("Mensaje")
        .child(&placeholder("Ningún mensaje seleccionado", ""))
        .build();

    let inner = adw::NavigationSplitView::builder().sidebar(&list).content(&reader).build();
    let outer = adw::NavigationSplitView::builder()
        .sidebar(&folders)
        .content(&adw::NavigationPage::builder().title("Rustlook").child(&inner).build())
        .build();

    adw::ApplicationWindow::builder()
        .application(app)
        .title("Rustlook")
        .default_width(1200)
        .default_height(800)
        .content(&outer)
        .build()
        .present();
}

fn placeholder(title: &str, description: &str) -> gtk::Widget {
    let page = adw::StatusPage::builder().title(title).description(description).build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&page));
    view.upcast()
}
