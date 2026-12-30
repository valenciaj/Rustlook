// SPDX-License-Identifier: GPL-3.0-or-later
//! HTML mail viewer in safe mode: no JavaScript, no remote content (CSP), and links open in the
//! browser.
//!
//! WebKitGTK is only packaged for Linux: on macOS and Windows, the system's own web view is used
//! (`native_web.rs`) and, if there is none, the message is shown as plain text.

use crate::link_address::Judge;
#[cfg(not(target_os = "linux"))]
use adw::prelude::BinExt;
use gtk::prelude::*;
#[cfg(target_os = "linux")]
use webkit::prelude::*;

/// Security policy: nothing external; only inline styles and embedded images.
pub const CSP: &str =
    "default-src 'none'; style-src 'unsafe-inline'; img-src data: cid:; font-src data:";

/// CSP that also allows loading remote images (if the user enables it).
pub const CSP_REMOTE_IMAGES: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data: cid: https: http:; font-src data:";

/// Images fit the width of the page without losing their shape. The ones with a height of a few
/// pixels keep it: they are lines, spacers and tracking pixels, a tiny image stretched on purpose,
/// and in their own shape they would become big squares. Tracking pixels are not even drawn.
/// `:where` lets the mail's styles win.
fn image_style() -> String {
    let sizes = |attribute: &str, pixels: std::ops::RangeInclusive<u8>| {
        pixels
            .map(|n| format!("[{attribute}=\"{n}\"],[{attribute}=\"{n}px\"]"))
            .collect::<Vec<_>>()
            .join(",")
    };
    format!(
        "img{{max-width:100%}}img:where(:not({thin})){{height:auto}}\
         img:where({flat}):where({narrow}){{visibility:hidden}}",
        thin = sizes("height", 0..=9),
        flat = sizes("height", 0..=1),
        narrow = sizes("width", 0..=10),
    )
}

/// Wraps the mail's HTML with the CSP and a readable base style. `extra_css` is appended to
/// the base style (e.g. the dark theme's).
pub fn wrap_html(html: &str, remote_images: bool, extra_css: &str) -> String {
    let csp = if remote_images { CSP_REMOTE_IMAGES } else { CSP };
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\
         <style>body{{font-family:sans-serif;margin:0;padding:4px;overflow-wrap:anywhere}}\
         {images}{extra_css}</style></head><body>{html}</body></html>",
        images = image_style()
    )
}

/// Opens a link of the message: `mailto:` in the composer and web pages outside. Other kinds of
/// address are ignored.
fn open_link(uri: &str, window: Option<&gtk::Window>) {
    if rustlook_core::mailto::is_mailto(uri) {
        crate::mailto::receive(uri.into());
    } else if ["http://", "https://"].iter().any(|s| uri.starts_with(s)) {
        gtk::UriLauncher::new(uri).launch(window, gtk::gio::Cancellable::NONE, |_| {});
    }
}

fn page(html: &str, remote_images: bool) -> String {
    let extra =
        if crate::appearance::dark_messages() { crate::appearance::html_dark_style() } else { "" };
    wrap_html(html, remote_images, extra)
}

/// Message as plain text, without loading anything external.
#[cfg(not(target_os = "linux"))]
fn as_text(html: &str) -> gtk::Widget {
    let buffer = gtk::TextBuffer::new(None);
    buffer.set_text(mail_parser::decoders::html::html_to_text(html).trim());
    let text = gtk::TextView::builder()
        .buffer(&buffer)
        .editable(false)
        .cursor_visible(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .css_classes([crate::appearance::PLAIN_BODY_CLASS])
        .build();
    gtk::ScrolledWindow::builder().child(&text).vexpand(true).hexpand(true).build().upcast()
}

#[cfg(not(target_os = "linux"))]
pub const HOOKS: crate::native_web::Hooks = crate::native_web::Hooks {
    open: open_link,
    key: crate::shortcuts::run_key,
    data_dir: || rustlook_service::default_data_dir().ok().map(|d| d.join("webview")),
};

#[cfg(not(target_os = "linux"))]
pub fn new(html: &str, remote_images: bool, judge: Judge) -> gtk::Widget {
    let area = adw::Bin::builder().vexpand(true).hexpand(true).build();
    let (weak, source) = (area.downgrade(), html.to_string());
    crate::native_web::show(&area, page(html, remote_images), HOOKS, judge, move || {
        if let Some(area) = weak.upgrade() {
            area.set_child(Some(&as_text(&source)));
        }
    });
    area.upcast()
}

#[cfg(target_os = "linux")]
pub fn new(html: &str, remote_images: bool, judge: Judge) -> gtk::Widget {
    crate::link_address::overlay(&web_view(&page(html, remote_images)), judge)
}

/// View with a page from [`wrap_html`].
#[cfg(target_os = "linux")]
pub fn web_view(page: &str) -> webkit::WebView {
    let settings = webkit::Settings::builder()
        .enable_javascript(false)
        .enable_javascript_markup(false)
        .enable_webaudio(false)
        .enable_webgl(false)
        .enable_page_cache(false)
        .enable_developer_extras(false)
        .media_playback_requires_user_gesture(true)
        .build();
    let view = webkit::WebView::builder().settings(&settings).vexpand(true).hexpand(true).build();

    // First load (about:blank with our HTML) allowed; everything else opens outside.
    view.connect_decide_policy(|view, decision, kind| {
        if kind != webkit::PolicyDecisionType::NavigationAction
            && kind != webkit::PolicyDecisionType::NewWindowAction
        {
            return false;
        }
        let Some(nav) = decision.downcast_ref::<webkit::NavigationPolicyDecision>() else {
            return false;
        };
        let uri = nav
            .navigation_action()
            .and_then(|a| a.request())
            .and_then(|r| r.uri())
            .map(|u| u.to_string())
            .unwrap_or_default();
        if uri.is_empty() || uri.starts_with("about:") {
            return false;
        }
        decision.ignore();
        open_link(&uri, view.root().and_downcast::<gtk::Window>().as_ref());
        true
    });

    view.load_html(page, None);
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_with_csp() {
        let h = wrap_html("<p>Hola</p>", false, "");
        assert!(h.contains("Content-Security-Policy"));
        assert!(h.contains("default-src 'none'"));
        assert!(h.contains("<p>Hola</p>"));
        assert!(!h.contains("https:"));
        assert!(wrap_html("", true, "").contains("img-src data: cid: https: http:"));
        // A tracking pixel of 10x1 must not grow into a square.
        assert!(h.contains("img:where(:not([height=\"0\"],[height=\"0px\"],[height=\"1\"]"));
        assert!(wrap_html("", false, "p{x:y}").contains("p{x:y}</style>"));
    }
}
