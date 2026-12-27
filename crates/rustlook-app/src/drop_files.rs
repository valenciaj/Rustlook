// SPDX-License-Identifier: GPL-3.0-or-later
//! Files dropped on the composer from the file manager.

use crate::attachments::read_file;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use rustlook_core::AttachmentData;
use rustlook_i18n::{tr, trf};
use std::path::PathBuf;

/// What was dropped, already read.
#[derive(Debug, Default)]
pub struct Dropped {
    pub files: Vec<AttachmentData>,
    /// Web addresses: browsers give a dragged link as if it were a file.
    pub links: Vec<String>,
    /// Names of the folders, which cannot be attached.
    pub folders: Vec<String>,
    /// Names of what could not be read.
    pub failed: Vec<String>,
}

impl Dropped {
    fn read(items: Vec<(String, Option<PathBuf>)>) -> Self {
        let mut out = Self::default();
        for (uri, path) in items {
            let Some(path) = path else {
                let web = ["http://", "https://", "mailto:"].iter().any(|s| uri.starts_with(s));
                if web {
                    out.links.push(uri)
                } else {
                    out.failed.push(uri)
                }
                continue;
            };
            let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
            if path.is_dir() {
                out.folders.push(name);
                continue;
            }
            match read_file(&path) {
                Ok(f) => out.files.push(f),
                Err(_) => out.failed.push(name),
            }
        }
        out
    }

    /// What to tell the user about what was not attached; empty if there is nothing.
    pub fn problems(&self) -> String {
        let mut lines = Vec::new();
        if !self.folders.is_empty() {
            lines.push(trf!(
                "Folders cannot be attached; compress them first: {names}",
                names = self.folders.join(", ")
            ));
        }
        if !self.failed.is_empty() {
            lines.push(trf!("Could not attach: {names}", names = self.failed.join(", ")));
        }
        lines.join("\n")
    }
}

/// Lets files be dropped anywhere on `area`, which says so while they are over it.
pub fn accept(area: &gtk::Overlay, done: impl Fn(Dropped) + 'static) {
    install_css();
    let hint = adw::StatusPage::builder()
        .icon_name("mail-attachment-symbolic")
        .title(tr("Drop to attach"))
        .css_classes(["compact", "drop-files"])
        .can_target(false)
        .visible(false)
        .build();
    area.add_overlay(&hint);
    area.add_css_class("drop-area");

    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    // Before the text, which would insert the paths of the files.
    target.set_propagation_phase(gtk::PropagationPhase::Capture);
    let h = hint.clone();
    target.connect_enter(move |_, _, _| {
        h.set_visible(true);
        gdk::DragAction::COPY
    });
    let h = hint.clone();
    target.connect_leave(move |_| h.set_visible(false));
    let done = std::rc::Rc::new(done);
    target.connect_drop(move |_, value, _, _| {
        hint.set_visible(false);
        let Ok(list) = value.get::<gdk::FileList>() else { return false };
        let items = list.files().iter().map(|f: &gio::File| (f.uri().into(), f.path())).collect();
        // Afterwards: the other program waits for this function to return.
        let done = done.clone();
        glib::idle_add_local_once(move || done(Dropped::read(items)));
        true
    });
    area.add_controller(target);
}

fn install_css() {
    thread_local!(static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if DONE.replace(true) {
        return;
    }
    let Some(display) = gdk::Display::default() else { return };
    let css = gtk::CssProvider::new();
    css.load_from_string(
        "overlay.drop-area:drop(active) { box-shadow: none; } .drop-files { margin: 6px; border-radius: 12px; border: 2px dashed @accent_color; \
         background-color: alpha(@window_bg_color, 0.92); color: @accent_color; }",
    );
    gtk::style_context_add_provider_for_display(
        &display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_what_is_dropped() {
        let dir = std::env::temp_dir().join(format!("rustlook-drop-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("fotos")).unwrap();
        std::fs::write(dir.join("nota.txt"), "hola").unwrap();
        let item = |name: &str| (String::new(), Some(dir.join(name)));
        let web = "https://example.com/a.pdf";
        let d = Dropped::read(vec![
            item("nota.txt"),
            item("fotos"),
            item("no-existe.pdf"),
            (web.into(), None),
            ("sftp://servidor/b.pdf".into(), None),
        ]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(d.files.len(), 1);
        assert_eq!(d.files[0].filename.as_deref(), Some("nota.txt"));
        assert_eq!(d.files[0].data, b"hola");
        assert_eq!(d.links, [web]);
        assert_eq!(d.folders, ["fotos"]);
        assert_eq!(d.failed, ["no-existe.pdf", "sftp://servidor/b.pdf"]);
        assert_eq!(d.problems().lines().count(), 2);
        assert_eq!(Dropped::default().problems(), "");
    }
}
