// SPDX-License-Identifier: GPL-3.0-or-later
//! Inicio de sesión OAuth: abre el navegador y espera a que el usuario autorice.

use crate::run_bg;
use adw::prelude::*;
use rustlook_core::OAuthProvider;
use rustlook_oauth::Tokens;
use rustlook_service::Service;
use std::sync::Arc;
use std::time::Duration;

/// Tiempo máximo para completar el inicio de sesión en el navegador.
const TIMEOUT: Duration = Duration::from_secs(300);

/// Abre el navegador con la página del proveedor y espera la vuelta. Mientras, muestra
/// un aviso con el enlace (por si el navegador no se abre) y un botón Cancelar.
pub async fn authorize(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    provider: OAuthProvider,
    email: &str,
) -> Result<Tokens, String> {
    let (svc, hint) = (service.clone(), email.to_string());
    let auth = run_bg(async move { svc.start_oauth(provider, Some(&hint)).await })
        .await
        .map_err(|e| e.to_string())?;
    let url = auth.url().to_string();

    let link = gtk::LinkButton::builder()
        .uri(url.as_str())
        .label("Abrir la página de inicio de sesión")
        .build();
    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Copiar enlace")
        .css_classes(["flat"])
        .build();
    {
        let url = url.clone();
        copy.connect_clicked(move |b| b.clipboard().set_text(&url));
    }
    let row = gtk::Box::builder().halign(gtk::Align::Center).spacing(6).build();
    row.append(&link);
    row.append(&copy);
    let alert = adw::AlertDialog::builder()
        .heading(format!("Inicia sesión con {}", provider.label()))
        .body(
            "Continúa en el navegador y acepta el acceso de Rustlook al correo. \
             Este aviso se cerrará solo al terminar.",
        )
        .extra_child(&row)
        .build();
    alert.add_response("cancel", "Cancelar");
    alert.set_close_response("cancel");
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
    let cancel_tx = std::cell::RefCell::new(Some(cancel_tx));
    alert.connect_response(Some("cancel"), move |_, _| {
        if let Some(tx) = cancel_tx.take() {
            let _ = tx.send(());
        }
    });
    alert.present(Some(parent));

    gtk::UriLauncher::new(&url).launch(
        parent.root().and_downcast_ref::<gtk::Window>(),
        None::<&gtk::gio::Cancellable>,
        |r| {
            if let Err(e) = r {
                tracing::warn!(error = %e, "no se pudo abrir el navegador");
            }
        },
    );

    let result = run_bg(async move {
        tokio::select! {
            r = auth.finish(TIMEOUT) => r.map_err(|e| e.to_string()),
            _ = cancel_rx => Err("Inicio de sesión cancelado.".to_string()),
        }
    })
    .await;
    alert.force_close();
    result
}
