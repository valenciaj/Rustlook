// SPDX-License-Identifier: GPL-3.0-or-later
//! Mail pages in the system's own web view: WebView2 on Windows and WKWebView on macOS.
//!
//! GTK cannot draw those views, so they are placed on top of the GTK window, over an empty
//! widget (the *area*), and follow it: after each frame GTK paints, [`View::sync`] moves, crops
//! or hides them. They always cover what GTK draws, so they make room for dialogs and toasts.
//!
//! - Windows: a child window. While it has the keyboard, the shortcuts are handed to GTK.
//! - macOS: a borderless window attached to the main one, because GTK keeps for itself the mouse
//!   events of its own windows. It never takes the keyboard.
//!
//! The system says which link is under the pointer, and `link_address.rs` shows its address.
//!
//! The pages come from the internet: no JavaScript, no cookies kept, and no navigation. A page
//! is served from memory with a `sandbox` policy, and links are handed to [`Hooks::open`].

use crate::link_address::{self, Judge};
use gtk::gdk::{Key, ModifierType};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, PoisonError};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

const SCHEME: &str = "rustlook";

/// On top of the page's own policy. Without `allow-scripts`, `<meta http-equiv="refresh">` does
/// nothing either; `allow-popups` is for links that ask for a new tab.
const SANDBOX: &str = "sandbox allow-popups allow-popups-to-escape-sandbox";

/// What the view needs from the application.
#[derive(Clone, Copy)]
pub struct Hooks {
    /// Opens a link that was clicked.
    pub open: fn(&str, Option<&gtk::Window>),
    /// Runs the shortcut of a key pressed in the page. Returns whether there was one.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub key: fn(Key, ModifierType) -> bool,
    /// Folder for the browser engine's own files (Windows).
    pub data_dir: fn() -> Option<PathBuf>,
}

/// Position of the area in its window, in logical pixels from the top left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    /// macOS measures from the bottom.
    window_height: f64,
    scale: f64,
}

/// The page being shown. `wry` asks for something that could be used from another thread.
type Page = Arc<Mutex<String>>;

struct View {
    // Before `host`: it has to be dropped first.
    webview: WebView,
    host: platform::Host,
    page: Page,
    /// Different address for each page, or the view would think it is already there.
    serial: Cell<u32>,
    root: glib::WeakRef<gtk::Widget>,
    area: RefCell<glib::WeakRef<gtk::Widget>>,
    shown: Cell<Option<Place>>,
    /// Link under the pointer.
    link: RefCell<Option<String>>,
    judge: RefCell<Judge>,
    clock: RefCell<Option<(gdk::FrameClock, glib::SignalHandlerId)>>,
}

thread_local! {
    /// Starting a view is slow, so each window keeps its own for the next message.
    static VIEWS: RefCell<Vec<Rc<View>>> = const { RefCell::new(Vec::new()) };
    static CONTEXT: RefCell<Option<WebContext>> = const { RefCell::new(None) };
}

/// A page shown with [`show`], to print it.
#[derive(Clone)]
pub struct Shown(Rc<RefCell<Weak<View>>>);

/// Told once how it went.
type Done = Box<dyn FnOnce(Result<(), String>)>;

impl Shown {
    fn view(&self) -> Result<Rc<View>, String> {
        self.0.borrow().upgrade().ok_or_else(|| "the page is not on screen".into())
    }

    /// Opens the system's print dialog.
    pub fn print(&self) -> Result<(), String> {
        let view = self.view()?;
        platform::print(&view.webview).map_err(|e| e.to_string())
    }

    /// Saves the page as a PDF, in pages.
    pub async fn save_pdf(&self, path: &Path) -> Result<(), String> {
        let view = self.view()?;
        let result: Rc<RefCell<Option<Result<(), String>>>> = Rc::default();
        let done: Done = Box::new({
            let result = result.clone();
            move |r| *result.borrow_mut() = Some(r)
        });
        platform::save_pdf(&view.webview, path, done).map_err(|e| e.to_string())?;
        // The system answers from its own events, where GTK must not be used.
        loop {
            if let Some(r) = result.take() {
                return r;
            }
            glib::timeout_future(std::time::Duration::from_millis(100)).await;
        }
    }
}

/// Shows `html` over `area` while it is on screen. Calls `failed` if the system has no web view.
pub fn show(
    area: &impl IsA<gtk::Widget>,
    html: String,
    hooks: Hooks,
    judge: Judge,
    failed: impl Fn() + 'static,
) -> Shown {
    let html = Rc::new(html);
    let failed = Rc::new(failed);
    let current: Rc<RefCell<Weak<View>>> = Rc::default();
    let area = area.upcast_ref::<gtk::Widget>();
    let view = current.clone();
    area.connect_map(move |area| {
        if let Some(view) = view.borrow().upgrade() {
            view.sync();
            return;
        }
        // Later: starting a view runs the system's event loop, which must not happen while GTK
        // is laying out its widgets.
        let (area, view) = (area.downgrade(), view.clone());
        let (html, failed, judge) = (html.clone(), failed.clone(), judge.clone());
        glib::idle_add_local_once(move || {
            let Some(area) = area.upgrade().filter(|a| a.is_mapped()) else { return };
            if view.borrow().upgrade().is_some() {
                return;
            }
            match View::take(&area, hooks) {
                // It may have been closed while the view started.
                Ok(v) if area.is_mapped() => {
                    *view.borrow_mut() = Rc::downgrade(&v);
                    *v.area.borrow_mut() = area.downgrade();
                    *v.judge.borrow_mut() = judge;
                    v.load(html.to_string());
                    v.sync();
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "no web view: showing the message as text");
                    failed();
                }
            }
        });
    });
    let shown = Shown(current.clone());
    let view = current.clone();
    area.connect_unmap(move |_| {
        if let Some(view) = view.borrow().upgrade() {
            view.place(None);
        }
    });
    area.connect_destroy(link_address::remove_from);
    area.connect_unrealize(move |_| {
        if let Some(view) = current.take().upgrade() {
            *view.area.borrow_mut() = glib::WeakRef::new();
            view.place(None);
            view.load(String::new());
        }
    });
    shown
}

impl View {
    /// A free view of the area's window, or a new one.
    fn take(area: &gtk::Widget, hooks: Hooks) -> Result<Rc<View>, Box<dyn std::error::Error>> {
        let native = area.native().ok_or("the area is not in a window")?;
        let root = native.upcast_ref::<gtk::Widget>();
        let free = VIEWS.with_borrow(|views| {
            let free = |v: &&Rc<View>| {
                v.root.upgrade().as_ref() == Some(root) && v.area.borrow().upgrade().is_none()
            };
            views.iter().find(free).cloned()
        });
        if let Some(view) = free {
            return Ok(view);
        }
        let surface = native.surface().ok_or("the window is not ready")?;
        let host = platform::Host::new(&surface)?;
        let page = Page::default();
        let mut context = CONTEXT.take().unwrap_or_else(|| WebContext::new((hooks.data_dir)()));
        let built = build(&mut context, &host, page.clone(), root, hooks);
        CONTEXT.set(Some(context));
        let view = Rc::new(View {
            webview: built?,
            host,
            page,
            serial: Cell::new(0),
            root: root.downgrade(),
            area: RefCell::new(glib::WeakRef::new()),
            shown: Cell::new(None),
            link: RefCell::default(),
            judge: RefCell::new(link_address::no_judge()),
            clock: RefCell::new(None),
        });
        platform::connect(&view, hooks);
        let weak = Rc::downgrade(&view);
        let clock = surface.frame_clock();
        let id = clock.connect_after_paint(move |_| {
            if let Some(view) = weak.upgrade() {
                view.sync();
            }
        });
        *view.clock.borrow_mut() = Some((clock, id));
        // The system's window goes away with GTK's.
        let weak = Rc::downgrade(&view);
        root.connect_unrealize(move |_| {
            let gone = weak.upgrade();
            VIEWS
                .with_borrow_mut(|v| v.retain(|v| gone.as_ref().is_none_or(|g| !Rc::ptr_eq(v, g))));
        });
        VIEWS.with_borrow_mut(|v| v.push(view.clone()));
        Ok(view)
    }

    fn load(&self, html: String) {
        *self.page.lock().unwrap_or_else(PoisonError::into_inner) = html;
        self.serial.set(self.serial.get().wrapping_add(1));
        let url = format!("{}{}", origin(), self.serial.get());
        if let Err(e) = self.webview.load_url(&url) {
            tracing::warn!(error = %e, "could not show the message");
        }
    }

    /// Puts the view where its area is now.
    fn sync(&self) {
        let area = self.area.borrow().upgrade();
        self.place(area.and_then(|a| place_of(&a)));
    }

    /// Shows the address of the link that is now under the pointer.
    fn point_at(&self, link: Option<String>) {
        // The start of the page's own address is left out on Windows.
        let own = |l: &str| is_own(l) || l.starts_with(origin().trim_start_matches("http://"));
        let link = link.filter(|l| !l.is_empty() && !own(l));
        // macOS repeats it each time the pointer moves.
        if *self.link.borrow() == link {
            return;
        }
        *self.link.borrow_mut() = link;
        eprintln!("DIAG point_at {:?} area {}", self.link, self.area.borrow().upgrade().is_some());
        let Some(area) = self.area.borrow().upgrade() else { return };
        let area = area.downgrade();
        let (link, judge) = (self.link.borrow().clone(), self.judge.borrow().clone());
        let from_bottom = platform::pointer_from_bottom(self);
        // Later: this may be called while GTK or the web view are in the middle of something.
        glib::idle_add_local_once(move || {
            if let Some(area) = area.upgrade() {
                link_address::show_over(&area, link.as_deref(), &judge, from_bottom);
            }
        });
    }

    fn place(&self, place: Option<Place>) {
        if self.shown.replace(place) == place {
            return;
        }
        self.point_at(None);
        if let Err(e) = self.host.place(&self.webview, place) {
            tracing::warn!(error = %e, "could not move the web view");
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        if let Some((clock, id)) = self.clock.take() {
            clock.disconnect(id);
        }
    }
}

/// Address of the pages: WebView2 only accepts made-up schemes as a host name.
fn origin() -> String {
    if cfg!(windows) {
        format!("http://{SCHEME}.localhost/")
    } else {
        format!("{SCHEME}://localhost/")
    }
}

/// Is it the page itself (or a place inside it), and not a link to somewhere else?
fn is_own(url: &str) -> bool {
    url.starts_with(&origin()) || url.starts_with("about:")
}

fn build(
    context: &mut WebContext,
    host: &platform::Host,
    page: Page,
    root: &gtk::Widget,
    hooks: Hooks,
) -> wry::Result<WebView> {
    let root = root.downgrade();
    let open = move |url: String| {
        let root = root.clone();
        // Later: the web view is waiting for an answer.
        glib::idle_add_local_once(move || {
            let window = root.upgrade().and_downcast::<gtk::Window>();
            (hooks.open)(&url, window.as_ref());
        });
    };
    let open_new = open.clone();
    let builder = WebViewBuilder::new_with_web_context(context)
        .with_javascript_disabled()
        .with_incognito(true)
        .with_devtools(false)
        .with_focused(false)
        .with_visible(false)
        .with_general_autofill_enabled(false)
        // On macOS the view is never the active window.
        .with_accept_first_mouse(true)
        .with_custom_protocol(SCHEME.into(), move |_, _| {
            let html = page.lock().unwrap_or_else(PoisonError::into_inner).clone();
            wry::http::Response::builder()
                .header("Content-Type", "text/html; charset=utf-8")
                .header("Content-Security-Policy", SANDBOX)
                .header("Referrer-Policy", "no-referrer")
                .header("X-DNS-Prefetch-Control", "off")
                .header("Cache-Control", "no-store")
                .body(html.into_bytes().into())
                .expect("the headers are valid")
        })
        .with_navigation_handler(move |url| {
            let own = is_own(&url);
            if !own {
                open(url);
            }
            own
        })
        .with_new_window_req_handler(move |url, _| {
            if !is_own(&url) {
                open_new(url);
            }
            NewWindowResponse::Deny
        })
        .with_download_started_handler(|_, _| false);
    platform::configure(builder).build_as_child(host)
}

/// Where the area can be seen, or `None` if it is hidden or a dialog covers it.
fn place_of(area: &gtk::Widget) -> Option<Place> {
    if !area.is_mapped() || has_dialog(area) {
        return None;
    }
    let native = area.native()?;
    let bounds = area.compute_bounds(&native)?;
    let mut bottom = bounds.y() + bounds.height();
    let mut parent = area.parent();
    while let Some(widget) = parent {
        parent = widget.parent();
        if let Some(toasts) = widget.downcast_ref::<adw::ToastOverlay>() {
            for toast in children(toasts).filter(|c| Some(c) != toasts.child().as_ref()) {
                if let Some(t) = toast.compute_bounds(&native).filter(|t| t.height() > 0.0) {
                    bottom = bottom.min(t.y());
                }
            }
        }
    }
    let surface = native.surface()?;
    // The window's own shadow is part of the surface.
    let (dx, dy) = native.surface_transform();
    let left = (f64::from(bounds.x()) + dx).max(0.0).round();
    let top = (f64::from(bounds.y()) + dy).max(0.0).round();
    let right = (f64::from(bounds.x() + bounds.width()) + dx).min(surface.width().into()).round();
    let bottom = (f64::from(bottom) + dy).min(surface.height().into()).round();
    (right > left && bottom > top).then_some(Place {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
        window_height: surface.height().into(),
        scale: surface.scale(),
    })
}

fn children(widget: &impl IsA<gtk::Widget>) -> impl Iterator<Item = gtk::Widget> {
    std::iter::successors(widget.first_child(), |c| c.next_sibling())
}

/// Is there a dialog in front of the area? The one the area is in does not count.
fn has_dialog(area: &gtk::Widget) -> bool {
    use adw::prelude::{AdwApplicationWindowExt, AdwWindowExt};
    let Some(root) = area.root() else { return false };
    if let Some(w) = root.downcast_ref::<adw::ApplicationWindow>() {
        return w.visible_dialog().is_some_and(|d| !area.is_ancestor(&d));
    }
    root.downcast_ref::<adw::Window>()
        .is_some_and(|w| w.visible_dialog().is_some_and(|d| !area.is_ancestor(&d)))
}

#[cfg(windows)]
mod platform {
    use super::*;
    use gtk::glib::translate::FromGlib;
    use std::num::NonZeroIsize;
    use std::os::windows::ffi::OsStrExt;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
        COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN, COREWEBVIEW2_PRINT_DIALOG_KIND_SYSTEM,
        ICoreWebView2_7, ICoreWebView2_12, ICoreWebView2_16,
    };
    use webview2_com::{
        AcceleratorKeyPressedEventHandler, PrintToPdfCompletedHandler,
        StatusBarTextChangedEventHandler, take_pwstr,
    };
    use windows_core::{Interface, PCWSTR, PWSTR};
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetFocus, GetKeyState, MAPVK_VK_TO_CHAR, MapVirtualKeyW, VK_CONTROL, VK_F1, VK_F24,
        VK_MENU, VK_RETURN, VK_SHIFT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect, IsChild};
    use wry::dpi::{PhysicalPosition, PhysicalSize};
    use wry::raw_window_handle::{
        HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
    };
    use wry::{WebViewBuilderExtWindows, WebViewExtWindows};

    /// GTK's window, where the web view is a child window.
    pub struct Host(NonZeroIsize);

    impl HasWindowHandle for Host {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let raw = RawWindowHandle::Win32(Win32WindowHandle::new(self.0));
            // SAFETY: the view is dropped when GTK's window is unrealized, before it is destroyed.
            Ok(unsafe { WindowHandle::borrow_raw(raw) })
        }
    }

    impl Host {
        pub fn new(surface: &gdk::Surface) -> Result<Self, Box<dyn std::error::Error>> {
            let surface = surface
                .downcast_ref::<gdk_win32::Win32Surface>()
                .ok_or("GTK is not using Windows' own windows")?;
            Ok(Self(NonZeroIsize::new(surface.handle().0 as isize).ok_or("no window")?))
        }

        pub fn place(&self, webview: &WebView, place: Option<Place>) -> wry::Result<()> {
            let Some(p) = place else {
                focus_gtk(webview);
                return webview.set_visible(false);
            };
            let px = |v: f64| (v * p.scale).round() as i32;
            webview.set_bounds(wry::Rect {
                position: PhysicalPosition::new(px(p.x), px(p.y)).into(),
                size: PhysicalSize::new(px(p.width) as u32, px(p.height) as u32).into(),
            })?;
            webview.set_visible(true)
        }
    }

    pub fn configure(builder: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
        // Find, print, reload… make no sense in a message. Copying still works.
        builder.with_browser_accelerator_keys(false)
    }

    pub fn connect(view: &Rc<View>, hooks: Hooks) {
        // Clicking GTK's part of the window does not give it the keyboard back by itself.
        let click = gtk::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let weak = Rc::downgrade(view);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(view) = weak.upgrade() {
                focus_gtk(&view.webview);
            }
        });
        if let Some(root) = view.root.upgrade() {
            root.add_controller(click);
        }

        let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            let mut code = 0;
            // SAFETY: both point to live variables.
            unsafe {
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut code)?;
            }
            let down =
                [COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN];
            if down.contains(&kind)
                && let Some(key) = key_of(code)
                && (hooks.key)(key, modifiers())
            {
                // SAFETY: `args` is valid during the call.
                unsafe { args.SetHandled(true)? };
            }
            Ok(())
        }));
        if let Err(e) = watch_links(view) {
            tracing::warn!(error = %e, "the address of the links will not be shown");
        }

        let mut token = Default::default();
        // SAFETY: the controller keeps its own reference to the handler.
        let added =
            unsafe { view.webview.controller().add_AcceleratorKeyPressed(&handler, &mut token) };
        if let Err(e) = added {
            tracing::warn!(error = %e, "shortcuts will not work while a message has the focus");
        }
    }

    /// What browsers write in their status bar is the link under the pointer.
    fn watch_links(view: &Rc<View>) -> windows_core::Result<()> {
        let webview: ICoreWebView2_12 = view.webview.webview().cast()?;
        if std::env::var_os("RL_BAR").is_some() {
            let r = unsafe { webview.Settings().and_then(|s| s.SetIsStatusBarEnabled(true)) };
            eprintln!("DIAG bar on {r:?}");
        }
        {
            let weak = Rc::downgrade(view);
            glib::timeout_add_local(std::time::Duration::from_secs(2), move || {
                let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
                let done = webview2_com::ExecuteScriptCompletedHandler::create(Box::new(|r, t| {
                    eprintln!("DIAG script {r:?} {t}");
                    Ok(())
                }));
                let script = windows_core::HSTRING::from(
                    "String((document.elementFromPoint(200,200)||{}).href)+' hover '+\
                     [...document.querySelectorAll('a:hover')].map(a=>a.href).join()",
                );
                let r = unsafe { view.webview.webview().ExecuteScript(&script, &done) };
                if r.is_err() {
                    eprintln!("DIAG script call {r:?}");
                }
                glib::ControlFlow::Continue
            });
        }
        let weak = Rc::downgrade(view);
        let handler = StatusBarTextChangedEventHandler::create(Box::new(move |webview, _| {
            let (Some(view), Some(webview)) = (weak.upgrade(), webview) else { return Ok(()) };
            let mut text = PWSTR::null();
            // SAFETY: it points to a live variable, and the text is ours to free.
            unsafe { webview.cast::<ICoreWebView2_12>()?.StatusBarText(&mut text)? };
            let text = take_pwstr(text);
            eprintln!("DIAG event {text:?}");
            view.point_at(Some(text));
            Ok(())
        }));
        let mut token = Default::default();
        // SAFETY: the view keeps its own reference to the handler.
        unsafe { webview.add_StatusBarTextChanged(&handler, &mut token) }
    }

    /// Distance from the pointer to the bottom of the page, in logical pixels.
    pub fn pointer_from_bottom(view: &View) -> f64 {
        let (mut pointer, mut page) = (POINT { x: 0, y: 0 }, RECT::default());
        // SAFETY: both point to live variables.
        let known = unsafe {
            GetCursorPos(&mut pointer) != 0
                && GetWindowRect(view.webview.hwnd().0 as _, &mut page) != 0
        };
        let scale = view.shown.get().map_or(1.0, |p| p.scale);
        if known { f64::from(page.bottom - pointer.y) / scale } else { f64::MAX }
    }

    pub fn print(webview: &WebView) -> Result<(), Box<dyn std::error::Error>> {
        // Not `window.print()`: the pages have no JavaScript.
        let webview: ICoreWebView2_16 = webview.webview().cast()?;
        // SAFETY: takes a plain number.
        unsafe { webview.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_SYSTEM)? };
        Ok(())
    }

    pub fn save_pdf(
        webview: &WebView,
        path: &Path,
        done: Done,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let webview: ICoreWebView2_7 = webview.webview().cast()?;
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let handler = PrintToPdfCompletedHandler::create(Box::new(move |result, saved| {
            done(match result {
                Ok(()) if saved => Ok(()),
                Ok(()) => Err("the PDF could not be written".into()),
                Err(e) => Err(e.to_string()),
            });
            Ok(())
        }));
        // SAFETY: the path ends in zero and is copied during the call; without settings, the
        // default ones are used.
        unsafe { webview.PrintToPdf(PCWSTR(path.as_ptr()), None, &handler)? };
        Ok(())
    }

    /// Gives the keyboard back to GTK if the page has it.
    fn focus_gtk(webview: &WebView) {
        let own = webview.hwnd().0;
        // SAFETY: they only compare window handles.
        let focused = unsafe { IsChild(own as _, GetFocus()) != 0 };
        if focused && let Err(e) = webview.focus_parent() {
            tracing::debug!(error = %e, "could not take the focus from the message");
        }
    }

    fn key_of(code: u32) -> Option<Key> {
        if (u32::from(VK_F1)..=u32::from(VK_F24)).contains(&code) {
            return Key::from_name(format!("F{}", code - u32::from(VK_F1) + 1));
        }
        if code == u32::from(VK_RETURN) {
            return Some(Key::Return);
        }
        // SAFETY: takes and returns plain numbers.
        let c = unsafe { MapVirtualKeyW(code, MAPVK_VK_TO_CHAR) };
        // The high bit marks dead keys.
        let c = char::from_u32(c & 0x7fff_ffff).filter(|c| !c.is_control())?;
        // SAFETY: takes and returns plain numbers.
        Some(unsafe { Key::from_glib(gdk::ffi::gdk_unicode_to_keyval(c.into())) }.to_lower())
    }

    fn modifiers() -> ModifierType {
        [
            (VK_CONTROL, ModifierType::CONTROL_MASK),
            (VK_SHIFT, ModifierType::SHIFT_MASK),
            (VK_MENU, ModifierType::ALT_MASK),
        ]
        .into_iter()
        // SAFETY: takes and returns plain numbers.
        .filter(|(code, _)| unsafe { GetKeyState((*code).into()) } < 0)
        .fold(ModifierType::empty(), |all, (_, m)| all | m)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, Sel};
    use objc2::{
        AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
    };
    use objc2_app_kit::{
        NSBackingStoreType, NSEvent, NSPrintInfo, NSPrintJobSavingURL, NSPrintOperation,
        NSPrintSaveJob, NSPrintingPaginationMode, NSTrackingArea, NSTrackingAreaOptions, NSWindow,
        NSWindowCollectionBehavior, NSWindowOrderingMode, NSWindowStyleMask,
    };
    use objc2_foundation::{NSCopying, NSPoint, NSRect, NSSize, NSString, NSURL};
    use std::cell::OnceCell;
    use std::ffi::c_void;
    use std::ptr::NonNull;
    use wry::WebViewExtMacOS;
    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::raw_window_handle::{
        AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle,
    };

    /// A borderless window attached to GTK's.
    pub struct Host {
        parent: Retained<NSWindow>,
        window: Retained<NSWindow>,
        attached: Cell<bool>,
        /// The web view does not keep its delegate.
        links: OnceCell<Retained<LinkWatcher>>,
    }

    define_class!(
        // SAFETY: `NSWindow` can be subclassed and there is no `Drop`.
        #[unsafe(super(NSWindow))]
        #[thread_kind = MainThreadOnly]
        #[name = "RustlookPageWindow"]
        struct PageWindow;

        impl PageWindow {
            /// It never takes the keyboard, but WebKit ignores the pointer in pages whose window
            /// is not the active one.
            #[unsafe(method(isKeyWindow))]
            fn is_key_window(&self) -> bool {
                true
            }
        }
    );

    impl HasWindowHandle for Host {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let view = self.window.contentView().ok_or(HandleError::Unavailable)?;
            let raw =
                RawWindowHandle::AppKit(AppKitWindowHandle::new(NonNull::from(&*view).cast()));
            // SAFETY: `self.window` keeps its content view.
            Ok(unsafe { WindowHandle::borrow_raw(raw) })
        }
    }

    impl Host {
        pub fn new(surface: &gdk::Surface) -> Result<Self, Box<dyn std::error::Error>> {
            let thread = MainThreadMarker::new().ok_or("not in the main thread")?;
            if surface.type_().name() != "GdkMacosToplevelSurface" {
                return Err("GTK is not using macOS's own windows".into());
            }
            let native = surface.property::<glib::Pointer>("native").cast::<NSWindow>();
            // SAFETY: it is GTK's NSWindow, alive while the surface is, or null.
            let parent = unsafe { Retained::retain(native) }.ok_or("no window")?;
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
            // SAFETY: called on the main thread; the window is released only by `Retained`.
            let window = unsafe {
                let window: Retained<PageWindow> = msg_send![
                    PageWindow::alloc(thread),
                    initWithContentRect: frame,
                    styleMask: NSWindowStyleMask::Borderless,
                    backing: NSBackingStoreType::Buffered,
                    defer: false,
                ];
                window.setReleasedWhenClosed(false);
                window.into_super()
            };
            window.setHasShadow(false);
            window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenAuxiliary);
            Ok(Self { parent, window, attached: Cell::new(false), links: OnceCell::new() })
        }

        pub fn place(&self, webview: &WebView, place: Option<Place>) -> wry::Result<()> {
            let Some(p) = place else {
                self.detach();
                return webview.set_visible(false);
            };
            let content = self.parent.contentView().map(|v| v.frame()).unwrap_or_default();
            let content = self.parent.convertRectToScreen(content);
            // From the bottom left corner of the screen.
            let y = content.origin.y + p.window_height - p.y - p.height;
            let frame = NSRect::new(
                NSPoint::new(content.origin.x + p.x, y),
                NSSize::new(p.width, p.height),
            );
            self.window.setFrame_display(frame, true);
            webview.set_bounds(wry::Rect {
                position: LogicalPosition::new(0.0, 0.0).into(),
                size: LogicalSize::new(p.width, p.height).into(),
            })?;
            webview.set_visible(true)?;
            if !self.attached.replace(true) {
                // SAFETY: both windows are alive, and it is detached before either goes away.
                unsafe {
                    self.parent.addChildWindow_ordered(&self.window, NSWindowOrderingMode::Above);
                }
            }
            Ok(())
        }

        fn detach(&self) {
            if self.attached.replace(false) {
                self.parent.removeChildWindow(&self.window);
                self.window.orderOut(None);
            }
        }
    }

    impl Drop for Host {
        fn drop(&mut self) {
            self.detach();
            self.window.close();
        }
    }

    pub fn configure(builder: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
        builder
    }

    struct LinkState {
        webview: Retained<AnyObject>,
        /// `wry`'s delegate, which goes on doing its work.
        delegate: Option<Retained<AnyObject>>,
        view: Weak<View>,
    }

    define_class!(
        // SAFETY: `NSObject` can be subclassed freely and there is no `Drop`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "RustlookLinkWatcher"]
        #[ivars = LinkState]
        /// Says which link is under the pointer. With JavaScript turned off, only a
        /// private method of the delegate tells it; if a macOS did not have it, nothing is shown.
        struct LinkWatcher;

        impl LinkWatcher {
            // SAFETY: the signature of `WKUIDelegatePrivate`.
            #[unsafe(method(_webView:mouseDidMoveOverElement:withFlags:userInfo:))]
            fn moved_over(
                &self,
                _: &AnyObject,
                element: Option<&AnyObject>,
                _: usize,
                _: *mut AnyObject,
            ) {
                let url = element.and_then(|e| {
                    // SAFETY: the method is checked first, and returns an `NSURL` or nil.
                    unsafe {
                        let known: bool =
                            msg_send![e, respondsToSelector: sel!(absoluteLinkURL)];
                        let url: Option<Retained<NSURL>> =
                            if known { msg_send![e, absoluteLinkURL] } else { None };
                        url
                    }
                });
                self.point_at(url.and_then(|u| u.absoluteString()).map(|u| u.to_string()));
            }

            #[unsafe(method(mouseEntered:))]
            fn entered(&self, _: &NSEvent) {}

            #[unsafe(method(mouseMoved:))]
            fn moved(&self, event: &NSEvent) {
                // SAFETY: every view has this method.
                let _: () = unsafe { msg_send![&*self.ivars().webview, mouseMoved: event] };
            }

            #[unsafe(method(mouseExited:))]
            fn exited(&self, _: &NSEvent) {
                self.point_at(None);
            }

            #[unsafe(method(respondsToSelector:))]
            fn responds(&self, selector: Sel) -> bool {
                // SAFETY: the signature of `NSObject`.
                unsafe {
                    let own: bool = msg_send![super(self), respondsToSelector: selector];
                    own || self
                        .ivars()
                        .delegate
                        .as_ref()
                        .is_some_and(|d| msg_send![&**d, respondsToSelector: selector])
                }
            }

            #[unsafe(method(forwardingTargetForSelector:))]
            fn forward(&self, _: Sel) -> *const AnyObject {
                self.ivars().delegate.as_ref().map_or(std::ptr::null(), Retained::as_ptr)
            }
        }
    );

    impl LinkWatcher {
        fn new(thread: MainThreadMarker, view: &Rc<View>) -> Retained<Self> {
            let webview = view.webview.webview();
            // SAFETY: the property holds an object or nil.
            let delegate = unsafe { msg_send![&*webview, UIDelegate] };
            let state = LinkState {
                webview: Retained::into_super(webview.clone()).into(),
                delegate,
                view: Rc::downgrade(view),
            };
            let this = Self::alloc(thread).set_ivars(state);
            // SAFETY: `init` of `NSObject`.
            let this: Retained<Self> = unsafe { msg_send![super(this), init] };
            // WebKit only follows the pointer in the active window, and this one never is.
            let options = NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::InVisibleRect
                | NSTrackingAreaOptions::ActiveInActiveApp;
            // SAFETY: the owner has the methods for those events. The area does not keep it, but
            // the view and its areas go away before it: see the order of the fields of `View`.
            unsafe {
                let area = NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    NSRect::ZERO,
                    options,
                    Some(&this),
                    None,
                );
                webview.addTrackingArea(&area);
                let _: () = msg_send![&*webview, setUIDelegate: &*this];
            }
            this
        }

        fn point_at(&self, url: Option<String>) {
            if let Some(view) = self.ivars().view.upgrade() {
                view.point_at(url);
            }
        }
    }

    /// Distance from the pointer to the bottom of the page.
    pub fn pointer_from_bottom(view: &View) -> f64 {
        NSEvent::mouseLocation().y - view.host.window.frame().origin.y
    }

    struct WaiterState {
        done: Cell<Option<Done>>,
        /// The operation does not keep its delegate: it keeps itself until it is told.
        me: Cell<Option<Retained<Waiter>>>,
    }

    define_class!(
        // SAFETY: `NSObject` can be subclassed freely and there is no `Drop`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "RustlookPrintWaiter"]
        #[ivars = WaiterState]
        struct Waiter;

        impl Waiter {
            // SAFETY: the signature `runOperationModalForWindow:…` asks for.
            #[unsafe(method(printOperationDidRun:success:contextInfo:))]
            fn did_run(&self, _: &NSPrintOperation, success: bool, _: *mut c_void) {
                let _me = self.ivars().me.take();
                if let Some(done) = self.ivars().done.take() {
                    done(if success { Ok(()) } else { Err("macOS could not write it".into()) });
                }
            }
        }
    );

    impl Waiter {
        fn new(thread: MainThreadMarker, done: Done) -> Retained<Self> {
            let state = WaiterState { done: Cell::new(Some(done)), me: Cell::new(None) };
            let this = Self::alloc(thread).set_ivars(state);
            // SAFETY: `init` of `NSObject`.
            let this: Retained<Self> = unsafe { msg_send![super(this), init] };
            this.ivars().me.set(Some(this.clone()));
            this
        }
    }

    /// Paper and margins to print with.
    fn print_info() -> Retained<NSPrintInfo> {
        let info = NSPrintInfo::sharedPrintInfo().copy();
        // Half an inch.
        for set in [
            NSPrintInfo::setTopMargin,
            NSPrintInfo::setBottomMargin,
            NSPrintInfo::setLeftMargin,
            NSPrintInfo::setRightMargin,
        ] {
            set(&info, 36.0);
        }
        info.setHorizontalPagination(NSPrintingPaginationMode::Fit);
        info.setVerticalPagination(NSPrintingPaginationMode::Automatic);
        info
    }

    /// Runs the operation over the page's window, with a dialog if there is no `done`.
    fn run_operation(
        webview: &WebView,
        info: &NSPrintInfo,
        done: Option<Done>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let thread = MainThreadMarker::new().ok_or("not in the main thread")?;
        let webview = webview.webview();
        let window = webview.window().ok_or("the page is not on screen")?;
        // SAFETY: called on the main thread. Both exist since macOS 11, the oldest supported.
        let operation = unsafe { webview.printOperationWithPrintInfo(info) };
        // Without a size, WebKit prints nothing.
        if let Some(view) = operation.view() {
            view.setFrame(webview.bounds());
        }
        operation.setShowsPrintPanel(done.is_none());
        operation.setShowsProgressPanel(done.is_none());
        let waiter = done.map(|done| Waiter::new(thread, done));
        let delegate: Option<&AnyObject> = waiter.as_deref().map(|w| w.as_ref());
        let selector = delegate.map(|_| sel!(printOperationDidRun:success:contextInfo:));
        // SAFETY: the delegate has that method and lives until it is called.
        unsafe {
            operation.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                &window,
                delegate,
                selector,
                std::ptr::null_mut(),
            );
        }
        Ok(())
    }

    pub fn print(webview: &WebView) -> Result<(), Box<dyn std::error::Error>> {
        run_operation(webview, &print_info(), None)
    }

    pub fn save_pdf(
        webview: &WebView,
        path: &Path,
        done: Done,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let path = path.to_str().ok_or("the path is not valid text")?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let info = print_info();
        // SAFETY: the value of that key is a URL.
        unsafe {
            info.setJobDisposition(NSPrintSaveJob);
            info.dictionary().insert(NSPrintJobSavingURL, url.as_ref());
        }
        run_operation(webview, &info, Some(done))
    }

    /// The page never has the keyboard: copies its selection when GTK does not use the key.
    pub fn connect(view: &Rc<View>, _: Hooks) {
        if let Some(thread) = MainThreadMarker::new() {
            let _ = view.host.links.set(LinkWatcher::new(thread, view));
        }

        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(view);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let command = mods.intersects(ModifierType::META_MASK | ModifierType::CONTROL_MASK);
            if let Some(view) = weak.upgrade()
                && command
                && key.to_lower() == Key::c
                && view.shown.get().is_some()
            {
                let webview = view.webview.webview();
                // SAFETY: `copy:` is an action every responder that can copy implements, with
                // the sender, which may be nil, as its only argument.
                unsafe {
                    let _: () = objc2::msg_send![
                        &*webview,
                        copy: Option::<&objc2::runtime::AnyObject>::None
                    ];
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        if let Some(root) = view.root.upgrade() {
            root.add_controller(keys);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_page_itself_opens_inside() {
        assert!(is_own(&format!("{}3#top", origin())));
        assert!(is_own("about:blank"));
        for url in ["https://example.com/", "mailto:ana@example.com", "file:///etc/passwd"] {
            assert!(!is_own(url), "{url}");
        }
    }
}
