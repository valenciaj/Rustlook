// SPDX-License-Identifier: GPL-3.0-or-later
//! Icon next to the clock of Windows: brings back the hidden window, has a small menu, says how
//! many unread messages there are and shows the notifications.
//!
//! Windows talks to the icon through a window of its own, which is never shown. Its messages
//! arrive in GTK's thread, from GTK's own loop.

use crate::shortcuts::{self, Command};
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_i18n::{tr, trf};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON,
    NIIF_RESPECT_QUIET_TIME, NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_BALLOONUSERCLICK, NIN_SELECT, NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetSystemMetrics, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MF_SEPARATOR, MF_STRING,
    PostMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXICON, SM_CXSMICON,
    SetForegroundWindow, SetMenuDefaultItem, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenu, WM_APP, WM_CONTEXTMENU, WM_NULL, WNDCLASSW, WS_POPUP,
};

/// Message that the icon sends to its window.
const FROM_ICON: u32 = WM_APP + 1;
/// `NIN_KEYSELECT`: chosen with the keyboard.
const KEY_SELECT: u32 = NIN_SELECT + 1;
/// Number of the icon in the program, given by `winresource`.
const ICON: usize = 1;

struct Tray {
    window: HWND,
    small: HICON,
    large: HICON,
    tip: String,
    shown: bool,
    /// Windows sends it when the taskbar has started again and has lost the icons.
    taskbar_created: u32,
    /// What clicking the last notification does.
    action: &'static str,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// Text for Windows, which ends in zero.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Copies as much of `text` as fits, without splitting a character.
fn put(target: &mut [u16], text: &str) {
    let mut at = 0;
    for c in text.chars() {
        let mut units = [0; 2];
        let units = c.encode_utf16(&mut units);
        if at + units.len() >= target.len() {
            break;
        }
        target[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    target[at] = 0;
}

impl Tray {
    fn new() -> Option<Self> {
        let class = wide("RustlookTray");
        // SAFETY: every text ends in zero and lives during the calls, and `receive` has the
        // signature of a window procedure.
        unsafe {
            let program = GetModuleHandleW(null());
            let icon = |metric| {
                let size = GetSystemMetrics(metric);
                let name = ICON as *const u16;
                LoadImageW(program, name, IMAGE_ICON, size, size, LR_DEFAULTCOLOR) as HICON
            };
            let info = WNDCLASSW {
                lpfnWndProc: Some(receive),
                hInstance: program,
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            RegisterClassW(&info);
            // Not a "message-only" window: those are not told that the taskbar has started again.
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                program,
                null(),
            );
            (!window.is_null()).then(|| Self {
                window,
                small: icon(SM_CXSMICON),
                large: icon(SM_CXICON),
                tip: "Rustlook".into(),
                shown: false,
                taskbar_created: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
                action: "app.activate",
            })
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            ..Default::default()
        }
    }

    fn tell(&self, message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
        // SAFETY: `data` is complete, with its size, and is copied during the call.
        unsafe { Shell_NotifyIconW(message, data) != 0 }
    }

    fn add(&mut self) {
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = FROM_ICON;
        data.hIcon = self.small;
        put(&mut data.szTip, &self.tip);
        self.shown = self.tell(NIM_ADD, &data);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        self.tell(NIM_SETVERSION, &data);
        if self.shown {
            tracing::info!("icon added next to the clock");
        } else {
            tracing::warn!("the icon next to the clock could not be added");
        }
    }

    fn set_tip(&mut self, tip: String) {
        self.tip = tip;
        let mut data = self.data();
        data.uFlags = NIF_TIP | NIF_SHOWTIP;
        put(&mut data.szTip, &self.tip);
        self.tell(NIM_MODIFY, &data);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.tell(NIM_DELETE, &self.data());
        // SAFETY: the window was created by this thread. The icons go away with the program.
        unsafe { DestroyWindow(self.window) };
    }
}

/// Adds the icon, until the application ends.
pub fn install(app: &adw::Application) {
    let Some(mut tray) = Tray::new() else {
        tracing::warn!("no window for the icon next to the clock");
        return;
    };
    tray.add();
    TRAY.set(Some(tray));
    app.connect_shutdown(|_| {
        // Dropped outside: Windows calls `receive` while it closes the window.
        let tray = TRAY.take();
        drop(tray);
    });
}

pub fn is_shown() -> bool {
    TRAY.with_borrow(|t| t.as_ref().is_some_and(|t| t.shown))
}

/// Says how many unread messages there are when pointing at the icon.
pub fn set_unread(unread: i64) {
    let tip = match unread {
        0 => "Rustlook".to_string(),
        n => trf!("Rustlook: {n} unread", n = n),
    };
    TRAY.with_borrow_mut(|t| {
        if let Some(t) = t {
            t.set_tip(tip);
        }
    });
}

/// Shows a notification of Windows. Clicking it runs `action`. Returns whether it could.
pub fn notify(
    title: &str,
    body: &str,
    priority: gio::NotificationPriority,
    action: &'static str,
) -> bool {
    TRAY.with_borrow_mut(|t| {
        let Some(t) = t.as_mut().filter(|t| t.shown) else { return false };
        t.action = action;
        let mut data = t.data();
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
        if priority != gio::NotificationPriority::Urgent {
            data.dwInfoFlags |= NIIF_RESPECT_QUIET_TIME;
        }
        data.hBalloonIcon = t.large;
        put(&mut data.szInfoTitle, title);
        // Without text, Windows shows nothing.
        put(&mut data.szInfo, if body.is_empty() { " " } else { body });
        t.tell(NIM_MODIFY, &data)
    })
}

/// Runs an action of the application, once Windows has finished with the message.
fn run(action: &'static str) {
    glib::idle_add_local_once(move || {
        let Some(app) = gio::Application::default() else { return };
        let Some(action) = action.strip_prefix("app.") else { return };
        // Until the database is open there are no actions, but there is a window.
        if app.lookup_action(action).is_some() {
            app.activate_action(action, None);
        } else {
            app.activate();
        }
    });
}

fn new_message() {
    run("app.activate");
    glib::idle_add_local_once(|| {
        let app = gio::Application::default().and_downcast::<gtk::Application>();
        let window = app.and_then(|a| a.active_window()).and_downcast::<adw::ApplicationWindow>();
        // With a dialog open, it is better to see it than to cover it with another one.
        let dialog = window.is_some_and(|w| w.visible_dialog().is_some());
        if shortcuts::is_available(Command::New, dialog) {
            shortcuts::run(Command::ViewMail);
            shortcuts::run(Command::New);
        }
    });
}

/// Shows the menu and waits for an answer.
fn show_menu(window: HWND, x: i32, y: i32) {
    let items = [
        tr("Open Rustlook"),
        tr("New message"),
        tr("Preferences"),
        // Separator.
        "",
        tr("Quit"),
    ];
    // SAFETY: the window belongs to this thread, and the texts live during each call.
    let chosen = unsafe {
        let menu = CreatePopupMenu();
        for (n, text) in items.iter().enumerate() {
            let kind = if text.is_empty() { MF_SEPARATOR } else { MF_STRING };
            AppendMenuW(menu, kind, n + 1, wide(text).as_ptr());
        }
        // In bold: it is what clicking the icon does.
        SetMenuDefaultItem(menu, 1, 0);
        // Without these two, the menu does not close when clicking elsewhere.
        SetForegroundWindow(window);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, x, y, 0, window, null());
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(menu);
        chosen
    };
    match chosen {
        1 => run("app.activate"),
        2 => new_message(),
        3 => {
            run("app.activate");
            run("app.preferences");
        }
        5 => run("app.quit"),
        _ => {}
    }
}

/// Receives the messages of the icon.
unsafe extern "system" fn receive(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == FROM_ICON {
        // Two numbers of 16 bits in each: what has happened, and where.
        let low = |n: usize| (n & 0xffff) as u16;
        match u32::from(low(lparam as usize)) {
            NIN_SELECT | KEY_SELECT => run("app.activate"),
            NIN_BALLOONUSERCLICK => {
                let action = TRAY.with(|t| Some(t.try_borrow().ok()?.as_ref()?.action));
                run(action.unwrap_or("app.activate"));
            }
            WM_CONTEXTMENU => {
                // Signed: a screen can be to the left of the main one.
                let (x, y) = (low(wparam) as i16, low(wparam >> 16) as i16);
                show_menu(window, x.into(), y.into());
            }
            _ => {}
        }
        return 0;
    }
    // Windows also calls this while the icon is being added or removed.
    TRAY.with(|t| {
        if let Ok(mut t) = t.try_borrow_mut()
            && let Some(t) = t.as_mut()
            && message == t.taskbar_created
        {
            t.add();
        }
    });
    // SAFETY: the same arguments that Windows has given.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_are_cut_between_characters() {
        let mut small = [9; 4];
        put(&mut small, "ñandú");
        assert_eq!(String::from_utf16_lossy(&small), "ñan\0");
        // An emoji takes two units: it does not fit in the last one.
        put(&mut small, "ab📧");
        assert_eq!(&small[..3], &wide("ab")[..]);
    }
}
