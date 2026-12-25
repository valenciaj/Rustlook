// SPDX-License-Identifier: GPL-3.0-or-later
//! Strip in the reader to unsubscribe from the newsletter of the open message.

use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::FolderRole;
use rustlook_i18n::{tr, trf};
use rustlook_service::{Service, unsubscribe::Unsubscribe};
use std::sync::Arc;

/// Hidden strip, shown once it is known that the message offers a way to unsubscribe.
pub fn bar(service: &Arc<Service>, message_id: i64, toasts: &adw::ToastOverlay) -> gtk::Widget {
    let row = gtk::Box::builder().spacing(8).visible(false).css_classes(["card"]).build();
    let (row2, svc, toasts) = (row.downgrade(), service.clone(), toasts.clone());
    glib::spawn_future_local(async move {
        let s2 = svc.clone();
        let method = run_bg(async move { offered(&s2, message_id) }).await;
        // The strip is gone if another message was opened in the meantime.
        if let (Some(method), Some(row)) = (method, row2.upgrade()) {
            fill(&row, &svc, message_id, method, &toasts);
        }
    });
    row.upcast()
}

/// Not in Junk: answering spammers confirms that the address is in use.
fn offered(service: &Service, message_id: i64) -> Option<Unsubscribe> {
    let role = {
        let store = service.store();
        let folder = store.message(message_id).ok()?.folder_id;
        store.folder(folder).ok()?.role
    };
    if role == Some(FolderRole::Junk) {
        return None;
    }
    service.unsubscribe_method(message_id).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "could not read the unsubscribe headers");
        None
    })
}

fn fill(
    row: &gtk::Box,
    service: &Arc<Service>,
    message_id: i64,
    method: Unsubscribe,
    toasts: &adw::ToastOverlay,
) {
    let image = gtk::Image::from_icon_name("mail-unread-symbolic");
    image.set_margin_start(10);
    let label = gtk::Label::builder()
        .label(tr("This message is from a newsletter or mailing list."))
        .wrap(true)
        .xalign(0.0)
        .hexpand(true)
        .build();
    let button = gtk::Button::builder().label(tr("Unsubscribe")).css_classes(["flat"]).build();
    button.set_margin_top(4);
    button.set_margin_bottom(4);
    button.set_margin_end(4);
    row.append(&image);
    row.append(&label);
    row.append(&button);
    row.set_visible(true);

    let (svc, toasts) = (service.clone(), toasts.clone());
    button.connect_clicked(move |b| confirm(b, &svc, message_id, &method, &toasts));
}

fn confirm(
    button: &gtk::Button,
    service: &Arc<Service>,
    message_id: i64,
    method: &Unsubscribe,
    toasts: &adw::ToastOverlay,
) {
    let target = method.target();
    let (body, accept) = match method {
        Unsubscribe::OneClick { .. } => (
            trf!("{target} will be asked to remove you from the list.", target = target),
            tr("Unsubscribe"),
        ),
        Unsubscribe::Email { .. } => (
            trf!("An email asking to be removed will be sent to {target}.", target = target),
            tr("Unsubscribe"),
        ),
        Unsubscribe::Web { .. } => (
            trf!(
                "This sender only allows it on its web page, at {target}. It will open in \
                 your browser.",
                target = target
            ),
            tr("Open page"),
        ),
    };
    let alert = adw::AlertDialog::new(Some(tr("Unsubscribe from this newsletter?")), Some(&body));
    alert.add_responses(&[("cancel", tr("Cancel")), ("accept", accept)]);
    alert.set_response_appearance("accept", adw::ResponseAppearance::Suggested);
    alert.set_close_response("cancel");
    let (b, svc, method, t) = (button.clone(), service.clone(), method.clone(), toasts.clone());
    alert.connect_response(Some("accept"), move |_, _| match &method {
        Unsubscribe::Web { url } => open(url, &t),
        _ => send(&b, &svc, message_id, &t),
    });
    alert.present(Some(toasts));
}

fn send(button: &gtk::Button, service: &Arc<Service>, message_id: i64, toasts: &adw::ToastOverlay) {
    button.set_sensitive(false);
    let (button, svc, toasts) = (button.clone(), service.clone(), toasts.clone());
    glib::spawn_future_local(async move {
        let s2 = svc.clone();
        let done = run_bg(async move { s2.unsubscribe(message_id).await }).await;
        let error = match done {
            Ok(method) => {
                button.set_label(tr("Request sent"));
                let text = match method {
                    Unsubscribe::Email { .. } => tr("Unsubscribe request sent by email"),
                    _ => tr("You have unsubscribed from the newsletter"),
                };
                toasts.add_toast(adw::Toast::new(text));
                return;
            }
            Err(e) => e,
        };
        button.set_sensitive(true);
        let toast = adw::Toast::builder()
            .title(trf!("Could not unsubscribe: {e}", e = error))
            .use_markup(false)
            .timeout(8)
            .build();
        // The address of the one-click request usually works as a page too.
        if let Ok(Some(Unsubscribe::OneClick { url })) = svc.unsubscribe_method(message_id) {
            toast.set_button_label(Some(tr("Open page")));
            let t = toasts.downgrade();
            toast.connect_button_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    open(&url, &t);
                }
            });
        }
        toasts.add_toast(toast);
    });
}

fn open(url: &str, toasts: &adw::ToastOverlay) {
    let window = toasts.root().and_downcast::<gtk::Window>();
    gtk::UriLauncher::new(url).launch(window.as_ref(), gtk::gio::Cancellable::NONE, |_| {});
}
