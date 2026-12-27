// SPDX-License-Identifier: GPL-3.0-or-later
//! Opens the composer for `mailto:` links, which come from the browser or from a message.
//!
//! Linux and Windows start Rustlook with the link as its argument, and the copy that was already
//! running receives it through the "mailto" action. macOS sends it as an event (`macos_url.rs`).

use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_core::mailto::{is_mailto, parse_mailto};
use rustlook_service::Service;
use std::cell::RefCell;
use std::sync::Arc;

const ACTION: &str = "mailto";

/// Where to open the composer.
struct Target {
    window: glib::WeakRef<adw::ApplicationWindow>,
    toasts: glib::WeakRef<adw::ToastOverlay>,
    service: Arc<Service>,
}

thread_local! {
    static TARGET: RefCell<Option<Target>> = const { RefCell::new(None) };
    /// Links that arrived before the database was open or without accounts.
    static PENDING: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The link Rustlook was started with. Any other argument is ignored: a badly encoded link must
/// not turn into a command.
pub fn from_args(args: &[String]) -> Option<&str> {
    args.get(1).map(String::as_str).filter(|a| is_mailto(a))
}

pub fn install(app: &adw::Application) {
    let action = gio::SimpleAction::new(ACTION, Some(glib::VariantTy::STRING));
    action.connect_activate(|_, link| {
        if let Some(link) = link.and_then(|l| l.str()) {
            receive(link.into());
        }
    });
    app.add_action(&action);
}

/// Gives the link to the copy of Rustlook that is running, or to this one if there is none.
pub fn send(app: &adw::Application, link: &str) {
    if let Err(e) = app.register(gio::Cancellable::NONE) {
        tracing::error!(error = %e, "could not register the application");
    }
    if app.is_registered() {
        app.activate_action(ACTION, Some(&link.to_variant()));
    }
}

/// Opens the composer for `link`, now or as soon as there is a window with an account.
pub fn receive(link: String) {
    // Without the link: it has addresses.
    tracing::info!("mailto link received");
    PENDING.with_borrow_mut(|p| p.push(link));
    glib::idle_add_local_once(open_pending);
}

/// The main window is ready. Returns `content` able to show the notice of a sent message.
pub fn ready(
    window: &adw::ApplicationWindow,
    service: &Arc<Service>,
    content: &gtk::Widget,
) -> adw::ToastOverlay {
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(content));
    TARGET.set(Some(Target {
        window: window.downgrade(),
        toasts: toasts.downgrade(),
        service: service.clone(),
    }));
    glib::idle_add_local_once(open_pending);
    toasts
}

/// Shows a notice over the main window, whatever the view.
pub fn toast(text: &str) {
    if let Some(t) = TARGET.with_borrow(|t| t.as_ref().and_then(|t| t.toasts.upgrade())) {
        t.add_toast(adw::Toast::new(text));
    }
}

fn open_pending() {
    let target = TARGET.with_borrow(|t| {
        let t = t.as_ref()?;
        Some((t.window.upgrade()?, t.toasts.clone(), t.service.clone()))
    });
    let Some((window, toasts, service)) = target else { return };
    let account = service.store().accounts().ok().and_then(|a| a.first().map(|a| a.id));
    let Some(account) = account else { return };
    for draft in PENDING.take().iter().filter_map(|l| parse_mailto(l)) {
        window.present();
        let toasts = toasts.clone();
        crate::compose::present(&window, &service, account, draft, None, move |toast| {
            if let Some(t) = toasts.upgrade() {
                t.add_toast(toast);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_link_in_first_place_is_taken() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let link = "mailto:ana@example.com";
        assert_eq!(from_args(&args(&["rustlook", link])), Some(link));
        assert_eq!(from_args(&args(&["rustlook", link, "token", "list"])), Some(link));
        assert_eq!(from_args(&args(&["rustlook"])), None);
        assert_eq!(from_args(&args(&["rustlook", "token", link])), None);
    }
}
