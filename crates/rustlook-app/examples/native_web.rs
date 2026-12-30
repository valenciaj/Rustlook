// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks on a real screen that mail pages are drawn over the GTK window (`src/native_web.rs`).
//!
//! `cargo run -p rustlook --example native_web -- <folder>` opens a window, goes through what can
//! happen to it and looks at the colours on the screen. It leaves the screenshots in the folder.

#[cfg(not(target_os = "linux"))]
#[path = "../src/native_web.rs"]
#[allow(dead_code)]
mod native_web;

#[cfg(not(target_os = "linux"))]
#[path = "../src/link_address.rs"]
mod link_address;

#[cfg(target_os = "linux")]
fn main() {
    eprintln!("On Linux, messages are shown with WebKitGTK.");
}

#[cfg(not(target_os = "linux"))]
fn main() {
    check::main();
}

#[cfg(not(target_os = "linux"))]
mod check {
    use super::link_address;
    use super::native_web::{self, Hooks, Shown};
    use adw::prelude::*;
    use gtk::{gdk, gio, glib};
    use rustlook_core::links::LinkRisk;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::Duration;

    static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    const HOOKS: Hooks = Hooks {
        open: |url, _| OPENED.lock().unwrap().push(url.into()),
        key: |key, mods| {
            let name = gtk::accelerator_name(key, mods);
            OPENED.lock().unwrap().push(format!("key {name}"));
            true
        },
        data_dir: || Some(std::env::temp_dir().join("rustlook-native-web")),
    };

    /// Everything a message may try; the page only stays green if none of it works.
    const TRICKS: &str = "<meta http-equiv=refresh content='0;url=https://example.com/refresh'>\
        <script>document.documentElement.style.background='red';\
        location='https://example.com/script'</script>\
        <img src=x onerror=\"document.documentElement.style.background='red'\">\
        <iframe src='https://example.com/frame'></iframe>\
        <iframe srcdoc='<meta http-equiv=refresh content=\"0;url=https://example.com/inner\">'>\
        </iframe>\
        <form id=f action='https://example.com/form'><input autofocus></form>";

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Colour {
        Green,
        Blue,
        Red,
    }

    fn message(colour: Colour, body: &str) -> (adw::Bin, Shown) {
        // The policy of `html_view.rs`.
        let html = format!(
            "<!DOCTYPE html><html style='background:{colour:?}'><head><meta charset=utf-8>\
             <meta http-equiv=Content-Security-Policy content=\"default-src 'none'; \
             style-src 'unsafe-inline'; img-src data: cid:; font-src data:\"></head>\
             <body style='color:white;font:28px sans-serif'><h1>Correo HTML ñ</h1>\
             <p><a href='https://example.com/link'>Link</a></p>{body}</body></html>"
        )
        .replace("Green", "rgb(0,170,0)")
        .replace("Blue", "rgb(0,0,220)");
        let area = adw::Bin::builder().vexpand(true).hexpand(true).build();
        let judge = std::rc::Rc::new(|_: &str| LinkRisk::Dangerous);
        let shown = native_web::show(&area, html, HOOKS, judge, || {
            eprintln!("there is no web view");
            std::process::exit(1);
        });
        (area, shown)
    }

    /// Lets the window go on for a while and saves the screen.
    async fn screenshot(file: &Path) -> gdk::Texture {
        glib::timeout_future(Duration::from_secs(3)).await;
        let _ = std::fs::remove_file(file);
        let name = file.to_str().expect("the path is text");
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms, System.Drawing; \
             $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; \
             $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height; \
             [System.Drawing.Graphics]::FromImage($i).CopyFromScreen(0, 0, 0, 0, $i.Size); \
             $i.Save('{name}')"
        );
        let command = if cfg!(windows) {
            vec!["powershell", "-NoProfile", "-Command", &script]
        } else {
            vec!["/usr/sbin/screencapture", "-x", name]
        };
        let command: Vec<_> = command.iter().map(std::ffi::OsStr::new).collect();
        gio::Subprocess::newv(&command, gio::SubprocessFlags::NONE)
            .expect("could not save the screen")
            .wait_future()
            .await
            .expect("could not save the screen");
        gdk::Texture::from_filename(file).expect("there is no screenshot")
    }

    /// Moves the pointer to that place of the screen (from 0 to 1). With `click`, it also clicks
    /// and, on Windows, presses Ctrl+K afterwards.
    async fn point(x: f64, y: f64, click: bool) {
        let press = if click {
            "[W.U]::mouse_event(2, 0, 0, 0, [System.UIntPtr]::Zero); \
             [W.U]::mouse_event(4, 0, 0, 0, [System.UIntPtr]::Zero); \
             Start-Sleep 2; [System.Windows.Forms.SendKeys]::SendWait('^k')"
        } else {
            // A real movement: placing the pointer is not always noticed.
            "[W.U]::mouse_event(1, 2, 2, 0, [System.UIntPtr]::Zero)"
        };
        let events =
            if click { ".mouseMoved, .leftMouseDown, .leftMouseUp" } else { ".mouseMoved" };
        let windows = format!(
            "Add-Type -Name U -Namespace W -MemberDefinition '\
             [DllImport(\"user32.dll\")] public static extern bool SetCursorPos(int x, int y); \
             [DllImport(\"user32.dll\")] public static extern void mouse_event(\
             uint f, uint x, uint y, uint d, System.UIntPtr e);'; \
             Add-Type -AssemblyName System.Windows.Forms; \
             $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; \
             [void][W.U]::SetCursorPos([int]($b.Width * {x}), [int]($b.Height * {y})); \
             Start-Sleep 1; {press}"
        );
        let macos = format!(
            "import CoreGraphics; import Foundation; \
             let b = CGDisplayBounds(CGMainDisplayID()); \
             let p = CGPoint(x: b.width * {x}, y: b.height * {y}); \
             let near = CGPoint(x: p.x + 3, y: p.y + 3); \
             CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: near, \
             mouseButton: .left)?.post(tap: .cghidEventTap); usleep(300000); \
             for t in [CGEventType]([{events}]) {{ \
             CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, \
             mouseButton: .left)?.post(tap: .cghidEventTap); usleep(300000) }}"
        );
        let command = if cfg!(windows) {
            let script = std::env::temp_dir().join("rustlook-click.ps1");
            std::fs::write(&script, windows).expect("could not write the script");
            vec![
                "powershell".into(),
                "-NoProfile".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-File".into(),
                script.into_os_string(),
            ]
        } else {
            let script = std::env::temp_dir().join("rustlook-click.swift");
            std::fs::write(&script, macos).expect("could not write the script");
            vec![std::ffi::OsString::from("/usr/bin/swift"), script.into_os_string()]
        };
        let command: Vec<_> = command.iter().map(|c| c.as_os_str()).collect();
        gio::Subprocess::newv(&command, gio::SubprocessFlags::NONE)
            .expect("could not click")
            .wait_future()
            .await
            .expect("could not click");
        glib::timeout_future(Duration::from_secs(2)).await;
    }

    /// Part of the bottom left of the page, in thousandths, that is no longer of its colour.
    fn covered(screen: &gdk::Texture, page: Colour) -> usize {
        let (width, height) = (screen.width() as usize, screen.height() as usize);
        let mut data = vec![0; width * height * 4];
        screen.download(&mut data, width * 4);
        let is_page = |x: usize, y: usize| {
            let p = &data[(y * width + x) * 4..][..4];
            match page {
                Colour::Blue => p[0] > 130 && p[1].max(p[2]) < 100,
                Colour::Green => p[1] > 130 && p[0].max(p[2]) < 100,
                Colour::Red => p[2] > 130 && p[0].max(p[1]) < 100,
            }
        };
        // The page is the only thing with that colour: its edges are the first and last pixels.
        let (mut left, mut right, mut bottom) = (width, 0, 0);
        for y in 0..height {
            for x in (0..width).filter(|x| is_page(*x, y)) {
                (left, right, bottom) = (left.min(x), right.max(x), y);
            }
        }
        if left >= right {
            return 0;
        }
        let (columns, rows) = ((right - left) / 8, height / 60);
        let corner = (bottom.saturating_sub(rows)..bottom)
            .flat_map(|y| (left..left + columns).map(move |x| (x, y)));
        corner.filter(|(x, y)| !is_page(*x, *y)).count() * 1000 / (columns * rows).max(1)
    }

    /// Part of the screen with that colour, in thousandths. Screens change colours slightly.
    fn amount(screen: &gdk::Texture, colour: Colour) -> usize {
        let (width, height) = (screen.width() as usize, screen.height() as usize);
        let mut data = vec![0; width * height * 4];
        screen.download(&mut data, width * 4);
        let found = data.as_chunks::<4>().0.iter().filter(|p| {
            // Blue, green, red.
            let (high, low) = match colour {
                Colour::Green => (p[1], p[0].max(p[2])),
                Colour::Blue => (p[0], p[1].max(p[2])),
                Colour::Red => (p[2], p[0].max(p[1])),
            };
            high > 130 && low < 100 && high - low > 80
        });
        found.count() * 1000 / (width * height)
    }

    async fn run(window: adw::ApplicationWindow, folder: PathBuf) {
        let mut ok = true;
        let mut check = |what: &str, good: bool| {
            println!("{}: {what}", if good { "ok" } else { "FAILED" });
            ok &= good;
        };
        let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        slot.append(&gtk::Label::new(Some("Header drawn by GTK")));
        let stack = gtk::Stack::new();
        stack.add_named(&slot, Some("mail"));
        stack.add_named(&gtk::Label::new(Some("Another view")), Some("other"));
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&stack));
        window.set_content(Some(&toasts));

        let (first, _) = message(Colour::Green, TRICKS);
        slot.append(&first);
        // The first time, the system starts its browser engine.
        glib::timeout_future(Duration::from_secs(10)).await;
        let screen = screenshot(&folder.join("1-message.png")).await;
        let full = amount(&screen, Colour::Green);
        println!("green: {full}/1000, red: {}/1000", amount(&screen, Colour::Red));
        check("the message is drawn", full > 100);
        check("without running scripts", amount(&screen, Colour::Red) < full / 10);
        let opened = OPENED.lock().unwrap().clone();
        check(&format!("nothing opens by itself {opened:?}"), opened.is_empty());

        let toast = adw::Toast::builder().title("Message archived").timeout(0).build();
        toasts.add_toast(toast.clone());
        let screen = screenshot(&folder.join("2-toast.png")).await;
        let less = amount(&screen, Colour::Green);
        println!("green: {less}/1000");
        check("makes room for a toast", less < full && less > full / 2);
        toast.dismiss();

        let dialog = adw::AlertDialog::new(Some("Delete?"), Some("A dialog over the message"));
        dialog.add_response("no", "No");
        dialog.present(Some(&window));
        let screen = screenshot(&folder.join("3-dialog.png")).await;
        check("hides under a dialog", amount(&screen, Colour::Green) < full / 10);
        dialog.force_close();
        let screen = screenshot(&folder.join("4-closed.png")).await;
        check("comes back after the dialog", amount(&screen, Colour::Green) > full * 9 / 10);

        let popover = gtk::Popover::builder()
            .child(&gtk::Label::builder().label("A menu").height_request(200).build())
            .build();
        popover.set_parent(slot.first_child().as_ref().expect("there is a header"));
        popover.popup();
        let screen = screenshot(&folder.join("5-menu.png")).await;
        let less = amount(&screen, Colour::Green);
        println!("green: {less}/1000");
        check("menus go over it", less < full * 99 / 100 && less > full / 2);
        popover.unparent();

        stack.set_visible_child_name("other");
        let screen = screenshot(&folder.join("6-other-view.png")).await;
        check("hides with its view", amount(&screen, Colour::Green) < full / 10);
        stack.set_visible_child_name("mail");
        let screen = screenshot(&folder.join("7-back.png")).await;
        check("comes back with its view", amount(&screen, Colour::Green) > full * 9 / 10);

        slot.remove(&first);
        // More than the 2 MB that WebView2 takes as text.
        let big = format!(
            "<a href='https://example.com/big' style='position:fixed;inset:0'></a><!--{}-->",
            "x".repeat(3_000_000)
        );
        let (second, shown) = message(Colour::Blue, &big);
        slot.append(&second);
        let screen = screenshot(&folder.join("8-next-message.png")).await;
        check("shows the next message", amount(&screen, Colour::Blue) > full * 9 / 10);
        check("and not the previous one", amount(&screen, Colour::Green) < full / 10);

        let pdf = folder.join("message.pdf");
        let _ = std::fs::remove_file(&pdf);
        let saved = glib::future_with_timeout(Duration::from_secs(60), shown.save_pdf(&pdf)).await;
        println!("PDF: {saved:?}");
        let data = std::fs::read(&pdf).unwrap_or_default();
        check("saves a PDF", data.starts_with(b"%PDF") && data.len() > 1000);

        window.maximize();
        let screen = screenshot(&folder.join("9-maximized.png")).await;
        let more = amount(&screen, Colour::Blue);
        println!("blue: {more}/1000");
        check("follows the size of the window", more > full * 5 / 4);

        // The window covers most of the screen, and the whole page is a link.
        let before = covered(&screen, Colour::Blue);
        point(0.5, 0.5, false).await;
        let screen = screenshot(&folder.join("10-link.png")).await;
        let after = covered(&screen, Colour::Blue);
        println!("corner: {before}/1000 before, {after}/1000 on a link");
        check("shows the address of the link", after > before + 300);

        point(0.5, 0.5, true).await;
        let opened = OPENED.lock().unwrap().clone();
        println!("{opened:?}");
        let links = opened.iter().filter(|o| *o == "https://example.com/big").count();
        check("a link opens outside, once", links == 1);
        if cfg!(windows) {
            check("shortcuts work after a click", opened.contains(&"key <Control>k".into()));
        }
        let screen = screenshot(&folder.join("11-clicked.png")).await;
        check("and the message stays", amount(&screen, Colour::Blue) > full * 5 / 4);

        window.close();
        glib::timeout_future(Duration::from_secs(1)).await;
        std::process::exit(if ok { 0 } else { 1 });
    }

    pub fn main() {
        let folder = std::env::args_os().nth(1).map(PathBuf::from).expect("which folder?");
        std::fs::create_dir_all(&folder).expect("could not create the folder");
        let folder = std::path::absolute(folder).expect("not a path");
        tracing_subscriber::fmt().with_writer(std::io::stderr).init();
        let app = adw::Application::builder().application_id("io.github.valenciaj.Check").build();
        app.connect_activate(move |app| {
            let window = adw::ApplicationWindow::builder()
                .application(app)
                .default_width(800)
                .default_height(600)
                .build();
            let style = gtk::CssProvider::new();
            style.load_from_string(link_address::CSS);
            gtk::style_context_add_provider_for_display(
                &gdk::Display::default().expect("there is a screen"),
                &style,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            window.present();
            // Closing the window must not end the program before it says how it went.
            std::mem::forget(app.hold());
            glib::spawn_future_local(run(window, folder.clone()));
        });
        app.run_with_args::<&str>(&[]);
    }
}
