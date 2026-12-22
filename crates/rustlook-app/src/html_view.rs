// SPDX-License-Identifier: GPL-3.0-or-later
//! HTML mail viewer with WebKitGTK, in safe mode: no JavaScript, no remote content (CSP), and
//! links open in the browser.

use gtk::prelude::*;
use webkit::prelude::*;

/// Security policy: nothing external; only inline styles and embedded images.
pub const CSP: &str =
    "default-src 'none'; style-src 'unsafe-inline'; img-src data: cid:; font-src data:";

/// CSP that also allows loading remote images (if the user enables it).
pub const CSP_REMOTE_IMAGES: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data: cid: https: http:; font-src data:";

/// Wraps the mail's HTML with the CSP and a readable base style. `extra_css` is appended to
/// the base style (e.g. the dark theme's).
pub fn wrap_html(html: &str, remote_images: bool, extra_css: &str) -> String {
    let csp = if remote_images { CSP_REMOTE_IMAGES } else { CSP };
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\
         <style>body{{font-family:sans-serif;margin:0;padding:4px;overflow-wrap:anywhere}}\
         img{{max-width:100%;height:auto}}{extra_css}</style></head><body>{html}</body></html>"
    )
}

pub fn new(html: &str, remote_images: bool) -> webkit::WebView {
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
        if uri.starts_with("http://") || uri.starts_with("https://") || uri.starts_with("mailto:") {
            let root = view.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            gtk::UriLauncher::new(&uri).launch(root.as_ref(), gtk::gio::Cancellable::NONE, |_| {});
        }
        true
    });

    let extra =
        if crate::appearance::dark_messages() { crate::appearance::html_dark_style() } else { "" };
    view.load_html(&wrap_html(html, remote_images, extra), None);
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
        assert!(wrap_html("", false, "p{x:y}").contains("p{x:y}</style>"));
    }
}
