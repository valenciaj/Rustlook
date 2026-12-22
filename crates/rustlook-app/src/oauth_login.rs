// SPDX-License-Identifier: GPL-3.0-or-later
//! OAuth sign-in: opens the browser and waits for the user to authorise.

use crate::run_bg;
use adw::prelude::*;
use rustlook_core::OAuthProvider;
use rustlook_i18n::{tr, trf};
use rustlook_oauth::Tokens;
use rustlook_service::Service;
use std::sync::Arc;
use std::time::Duration;

/// Maximum time to complete the sign-in in the browser.
const TIMEOUT: Duration = Duration::from_secs(300);

/// Opens the browser at the provider's page and waits for the return. Meanwhile, shows a
/// notice with the link (in case the browser does not open) and a Cancel button.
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

    let link =
        gtk::LinkButton::builder().uri(url.as_str()).label(tr("Open the sign-in page")).build();
    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text(tr("Copy link"))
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
        .heading(trf!("Sign in with {}", provider.label()))
        .body(tr("Continue in the browser and allow Rustlook to access your mail. This notice \
                closes by itself when finished."))
        .extra_child(&row)
        .build();
    alert.add_response("cancel", tr("Cancel"));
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
                tracing::warn!(error = %e, "could not open the browser");
            }
        },
    );

    let result = run_bg(async move {
        tokio::select! {
            r = auth.finish(TIMEOUT) => r.map_err(|e| e.to_string()),
            _ = cancel_rx => Err(tr("Sign-in cancelled.").to_string()),
        }
    })
    .await;
    alert.force_close();
    result
}
