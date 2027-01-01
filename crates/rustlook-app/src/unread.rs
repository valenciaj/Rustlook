// SPDX-License-Identifier: GPL-3.0-or-later
//! Number of unread messages on the icon of the application (macOS, Windows and KDE).

use crate::run_bg;
use gtk::glib;
use rustlook_core::FolderRole;
use rustlook_service::Service;
use std::sync::Arc;

/// Seconds between counts: it is a quick query, and messages are read and arrive in many places.
const EVERY: u32 = 2;

/// Keeps the number up to date.
pub fn start(service: &Arc<Service>) {
    #[cfg(target_os = "linux")]
    if !crate::tray_kde::is_shown() {
        return;
    }
    let service = service.clone();
    glib::spawn_future_local(async move {
        let mut shown = 0;
        loop {
            let svc = service.clone();
            let count = run_bg(async move {
                if !svc.settings().background.unread_badge {
                    return Ok(0);
                }
                svc.store().unread_by_role(FolderRole::Inbox)
            });
            match count.await {
                Ok(n) if n != shown => {
                    shown = n;
                    #[cfg(target_os = "macos")]
                    crate::macos::set_badge(n);
                    #[cfg(windows)]
                    crate::tray::set_unread(n);
                    #[cfg(target_os = "linux")]
                    crate::tray_kde::set_unread(n);
                }
                Ok(_) => {}
                Err(e) => tracing::debug!(error = %e, "could not count the unread messages"),
            }
            glib::timeout_future_seconds(EVERY).await;
        }
    });
}
