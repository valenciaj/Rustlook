// SPDX-License-Identifier: GPL-3.0-or-later
//! Makes Rustlook the system's mail application: the one that opens `mailto:` links.
//!
//! The packages register it as a candidate (`.desktop` file, `Info.plist`, Windows installer).
//! Choosing it is up to the user, from the row built here or from the system's settings.

use crate::icons::RowIcon;
use crate::prefs_dialog::PrefsDialog;
use adw::prelude::*;
use gtk::glib;
use rustlook_i18n::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Default,
    Other,
    /// Run without installing it: the system does not know about it.
    NotInstalled,
}

/// Row of Preferences → General.
pub fn row() -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(tr("Default mail application"))
        .build()
        .with_icon("starred-symbolic");
    let button =
        gtk::Button::builder().label(tr("Make default")).valign(gtk::Align::Center).build();
    row.add_suffix(&button);
    refresh(&row, &button);
    let r = row.downgrade();
    button.connect_clicked(move |b| {
        if let Err(e) = system::make_default() {
            tracing::warn!(error = %e, "could not become the default mail application");
            if let Some(d) = b.ancestor(PrefsDialog::static_type()) {
                let d = d.downcast::<PrefsDialog>().expect("checked type");
                d.add_toast(adw::Toast::new(tr("The system did not allow the change")));
            }
        }
        if let Some(r) = r.upgrade() {
            refresh(&r, b);
        }
    });
    // Windows and macOS ask the user outside Rustlook: look again on coming back.
    let watched = glib::WeakRef::<gtk::Window>::new();
    let (r, b) = (row.downgrade(), button.downgrade());
    row.connect_map(move |row| {
        let Some(w) = row.root().and_downcast::<gtk::Window>() else { return };
        if watched.upgrade().as_ref() == Some(&w) {
            return;
        }
        watched.set(Some(&w));
        let (r, b) = (r.clone(), b.clone());
        w.connect_is_active_notify(move |_| {
            if let (Some(r), Some(b)) = (r.upgrade(), b.upgrade()) {
                refresh(&r, &b);
            }
        });
    });
    row
}

fn refresh(row: &adw::ActionRow, button: &gtk::Button) {
    let status = system::status();
    row.set_subtitle(match status {
        Status::Default => tr("Rustlook opens the email links of the browser"),
        Status::Other if cfg!(windows) => tr("Choose Rustlook in Windows Settings"),
        Status::Other => tr("Another application opens the email links of the browser"),
        Status::NotInstalled => tr("Only available when Rustlook is installed"),
    });
    button.set_visible(status == Status::Other);
}

#[cfg(target_os = "linux")]
mod system {
    use super::Status;
    use gtk::gio;
    use gtk::gio::prelude::*;

    const TYPE: &str = "x-scheme-handler/mailto";

    fn is_rustlook(app: &gio::AppInfo) -> bool {
        app.id().is_some_and(|id| id.strip_suffix(".desktop") == Some(crate::APP_ID))
    }

    pub fn status() -> Status {
        if gio::AppInfo::default_for_type(TYPE, false).is_some_and(|a| is_rustlook(&a)) {
            Status::Default
        } else if gio::AppInfo::all_for_type(TYPE).iter().any(is_rustlook) {
            Status::Other
        } else {
            Status::NotInstalled
        }
    }

    pub fn make_default() -> Result<(), String> {
        let apps = gio::AppInfo::all_for_type(TYPE);
        let app = apps.iter().find(|a| is_rustlook(a)).ok_or("not installed")?;
        app.set_as_default_for_type(TYPE).map_err(|e| e.to_string())
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::Status;
    use objc2::rc::Retained;
    use objc2_foundation::{NSBundle, NSString};

    // Newer systems have a replacement in NSWorkspace, but it needs macOS 12.
    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        /// Takes two CFString, which are the same as NSString.
        fn LSSetDefaultHandlerForURLScheme(scheme: &NSString, bundle: &NSString) -> i32;
        /// Returns a CFString that the caller has to release, or null.
        fn LSCopyDefaultHandlerForURLScheme(scheme: &NSString) -> *mut NSString;
    }

    /// Only inside `Rustlook.app`.
    fn bundle() -> Option<Retained<NSString>> {
        NSBundle::mainBundle().bundleIdentifier()
    }

    pub fn status() -> Status {
        let Some(own) = bundle() else { return Status::NotInstalled };
        // SAFETY: `from_raw` takes over the reference that the function returns, if any.
        let current = unsafe {
            Retained::from_raw(LSCopyDefaultHandlerForURLScheme(&NSString::from_str("mailto")))
        };
        // Launch Services may return it in lower case.
        match current {
            Some(c) if c.to_string().eq_ignore_ascii_case(&own.to_string()) => Status::Default,
            _ => Status::Other,
        }
    }

    pub fn make_default() -> Result<(), String> {
        let own = bundle().ok_or("not installed")?;
        // SAFETY: both strings are valid during the call.
        match unsafe { LSSetDefaultHandlerForURLScheme(&NSString::from_str("mailto"), &own) } {
            0 => Ok(()),
            code => Err(format!("OSStatus {code}")),
        }
    }
}

#[cfg(windows)]
mod system {
    use super::Status;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::Shell::{
        ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR, ASSOCSTR_COMMAND, ASSOCSTR_PROGID, AssocQueryStringW,
        ShellExecuteW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    /// The same as in `data/windows/installer.nsi`.
    const PROG_ID: &str = "Rustlook.Url.mailto";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn query(what: ASSOCSTR, name: &str) -> Option<String> {
        let name = wide(name);
        let mut out = [0u16; 1024];
        let mut len = out.len() as u32;
        // SAFETY: `name` ends in 0, and `len` is the size of `out`.
        let result = unsafe {
            AssocQueryStringW(
                ASSOCF_INIT_IGNOREUNKNOWN,
                what,
                name.as_ptr(),
                null(),
                out.as_mut_ptr(),
                &mut len,
            )
        };
        // The length includes the final 0.
        (result == 0).then(|| String::from_utf16_lossy(&out[..(len as usize).saturating_sub(1)]))
    }

    pub fn status() -> Status {
        if query(ASSOCSTR_COMMAND, PROG_ID).is_none() {
            Status::NotInstalled
        } else if query(ASSOCSTR_PROGID, "mailto").as_deref() == Some(PROG_ID) {
            Status::Default
        } else {
            Status::Other
        }
    }

    /// Windows only lets the user change it: this opens its settings, at Rustlook's page on
    /// Windows 11 and at the list of default applications on Windows 10.
    pub fn make_default() -> Result<(), String> {
        let page = wide("ms-settings:defaultapps?registeredAppUser=Rustlook");
        // SAFETY: `page` ends in 0 and the rest is optional.
        let result = unsafe {
            ShellExecuteW(null_mut(), null(), page.as_ptr(), null(), null(), SW_SHOWNORMAL)
        };
        // Above 32 is success.
        if result as usize > 32 { Ok(()) } else { Err(format!("code {}", result as usize)) }
    }
}
