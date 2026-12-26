// SPDX-License-Identifier: GPL-3.0-or-later
//! S3 storage outside Preferences: links to files in the composer and background uploads.

use crate::attachments::{human_size, mime_type, read_files};
use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::{AttachmentData, SharedFile};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

enum Source {
    Path(PathBuf),
    Data(AttachmentData),
}

/// Files being uploaded from a composer to be sent as links.
pub struct Uploads {
    /// Progress or error, for the composer to show.
    pub status: gtk::Label,
    /// Says that the files behind the links are not encrypted, while there are links.
    pub notice: gtk::Label,
    /// Whether the message will be encrypted.
    encrypt: gtk::ToggleButton,
    /// Addresses of the shared files, without their signature.
    shared: RefCell<Vec<String>>,
    service: Arc<Service>,
    buffer: gtk::TextBuffer,
    send: gtk::Button,
    /// Adds attachments: used if one could not be uploaded.
    attach: Rc<dyn Fn(Vec<AttachmentData>)>,
    running: Cell<u32>,
}

impl Uploads {
    pub fn new(
        service: &Arc<Service>,
        buffer: &gtk::TextBuffer,
        send: &gtk::Button,
        encrypt: &gtk::ToggleButton,
        attach: Rc<dyn Fn(Vec<AttachmentData>)>,
    ) -> Rc<Self> {
        let label = || gtk::Label::builder().wrap(true).xalign(0.0).visible(false).build();
        let uploads = Rc::new(Self {
            status: label(),
            notice: label(),
            encrypt: encrypt.clone(),
            shared: RefCell::default(),
            service: service.clone(),
            buffer: buffer.clone(),
            send: send.clone(),
            attach,
            running: Cell::new(0),
        });
        uploads.reload_shared();
        let weak = Rc::downgrade(&uploads);
        let update = move || {
            if let Some(u) = weak.upgrade() {
                u.update_notice();
            }
        };
        let f = update.clone();
        buffer.connect_changed(move |_| f());
        encrypt.connect_toggled(move |_| update());
        uploads
    }

    /// Reads again which files are shared, to recognise their links in the text.
    fn reload_shared(&self) {
        let files = self.service.store().shared_files().unwrap_or_default();
        *self.shared.borrow_mut() = files.iter().map(|f| base(&f.url).to_string()).collect();
        self.update_notice();
    }

    fn update_notice(&self) {
        let shared = self.shared.borrow();
        let linked = !shared.is_empty() && {
            let (start, end) = self.buffer.bounds();
            has_link(&self.buffer.text(&start, &end, true), &shared)
        };
        self.notice.set_visible(linked);
        if self.encrypt.is_active() {
            self.notice.add_css_class("warning");
            self.notice.set_label(tr(
                "The message will be encrypted, but not the files sent as links: whoever runs \
                 the storage, or has the link, can read them.",
            ));
        } else {
            self.notice.remove_css_class("warning");
            self.notice.set_label(tr(
                "The files sent as links are not encrypted: whoever runs the storage, or has \
                 the link, can read them.",
            ));
        }
    }

    /// Sends the files as links. If the message will be encrypted, asks first.
    pub fn share_paths(self: Rc<Self>, parent: &impl IsA<gtk::Widget>, paths: Vec<PathBuf>) {
        if !self.encrypt.is_active() || paths.is_empty() {
            self.share(paths.into_iter().map(Source::Path).collect());
            return;
        }
        let alert = adw::AlertDialog::new(
            Some(tr("Upload without encryption?")),
            Some(tr(
                "This message will be encrypted, but files sent as links are not: whoever runs \
                 the storage, or has the link, can read them. If you attach them, they are \
                 encrypted with the message.",
            )),
        );
        alert.add_responses(&[
            ("cancel", tr("Cancel")),
            ("link", tr("Upload anyway")),
            ("attach", tr("Attach")),
        ]);
        alert.set_response_appearance("link", adw::ResponseAppearance::Destructive);
        alert.set_response_appearance("attach", adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some("attach"));
        alert.set_close_response("cancel");
        let paths = Cell::new(paths);
        alert.connect_response(None, move |_, r| match r {
            "link" => self.clone().share(paths.take().into_iter().map(Source::Path).collect()),
            "attach" => (self.attach)(read_files(paths.take())),
            _ => {}
        });
        alert.present(Some(parent));
    }

    /// Attaches the files, after asking whether the large ones should go as links.
    pub fn offer_links(
        self: Rc<Self>,
        parent: &impl IsA<gtk::Widget>,
        files: Vec<AttachmentData>,
        attach: Rc<dyn Fn(Vec<AttachmentData>)>,
    ) {
        let c = self.service.settings().storage;
        let limit = c.suggest_link_mb as usize * 1024 * 1024;
        let (large, small): (Vec<_>, Vec<_>) =
            files.into_iter().partition(|f| c.enabled && limit > 0 && f.data.len() >= limit);
        if !small.is_empty() {
            attach(small);
        }
        if large.is_empty() {
            return;
        }
        let names: Vec<String> = large
            .iter()
            .map(|f| {
                let name = f.filename.as_deref().unwrap_or_default();
                format!("{name} ({})", human_size(f.data.len() as i64))
            })
            .collect();
        let encrypt = self.encrypt.is_active();
        let warning = if encrypt {
            tr("This message will be encrypted, but files sent as links are not: whoever runs \
                the storage, or has the link, can read them. If you attach them, they are \
                encrypted with the message.")
        } else {
            tr("The files sent as links are not encrypted: whoever runs the storage, or has \
                the link, can read them.")
        };
        let question = trf!(
            "Many servers reject messages with large attachments. Rustlook can upload them to \
             your storage and send a link:\n\n{files}",
            files = names.join("\n")
        );
        let alert = adw::AlertDialog::new(
            Some(tr("Send as a link?")),
            Some(&format!("{question}\n\n{warning}")),
        );
        alert.add_responses(&[("attach", tr("Attach")), ("link", tr("Send a link"))]);
        let suggested = if encrypt { "attach" } else { "link" };
        alert.set_response_appearance(suggested, adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some(suggested));
        alert.set_close_response("attach");
        let large = Cell::new(Some(large));
        alert.connect_response(None, move |_, r| {
            let Some(files) = large.take() else { return };
            if r == "link" {
                self.clone().share(files.into_iter().map(Source::Data).collect());
            } else {
                attach(files);
            }
        });
        alert.present(Some(parent));
    }

    /// Uploads the files one by one and writes each link at the cursor.
    fn share(self: Rc<Self>, files: Vec<Source>) {
        if files.is_empty() {
            return;
        }
        self.running.set(self.running.get() + 1);
        self.send.set_sensitive(false);
        self.status.remove_css_class("error");
        self.status.set_visible(true);
        glib::spawn_future_local(async move {
            let mut errors = Vec::new();
            for f in files {
                let name = match &f {
                    Source::Path(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()),
                    Source::Data(d) => d.filename.clone(),
                }
                .unwrap_or_default();
                self.status.set_label(&trf!("Uploading “{name}”…", name = name));
                let svc = self.service.clone();
                let (result, back) = match f {
                    Source::Path(p) => {
                        let r =
                            run_bg(async move { svc.share_file(&p, &mime_type(&p, None)).await });
                        (r.await, None)
                    }
                    Source::Data(d) => {
                        let copy = d.clone();
                        (run_bg(async move { svc.share_data(d).await }).await, Some(copy))
                    }
                };
                match result {
                    Ok(file) => self.buffer.insert_at_cursor(&link_text(&file)),
                    Err(e) => {
                        errors.push(trf!("Could not upload “{name}”: {e}", name = name, e = e));
                        // It was chosen as an attachment: it is not lost.
                        if let Some(d) = back {
                            (self.attach)(vec![d]);
                        }
                    }
                }
            }
            self.reload_shared();
            self.running.set(self.running.get() - 1);
            if !errors.is_empty() {
                self.status.add_css_class("error");
                self.status.set_label(&errors.join("\n"));
            } else if self.running.get() == 0 {
                self.status.set_visible(false);
            }
            if self.running.get() == 0 {
                self.send.set_sensitive(true);
            }
        });
    }
}

/// Address of a shared file without its signature, which changes when it is sent.
fn base(url: &str) -> &str {
    url.split_once('?').map_or(url, |(base, _)| base)
}

/// Whether the text has a link to one of the `shared` files, outside quoted lines.
fn has_link(text: &str, shared: &[String]) -> bool {
    text.contains("://")
        && text
            .lines()
            .filter(|l| !l.starts_with('>'))
            .any(|l| shared.iter().any(|s| l.contains(s.as_str())))
}

/// What is written in the message for a shared file.
fn link_text(f: &SharedFile) -> String {
    let head = format!("{} ({}):\n{}\n", f.filename, human_size(f.size), f.url);
    let Some(expires) = f.expires_at else { return head };
    let hours = (expires - f.created_at).num_hours();
    match (hours + 12) / 24 {
        ..=1 => format!("{head}{}\n", tr("(the link works for 1 day)")),
        n => format!("{head}{}\n", trf!("(the link works for {n} days)", n = n)),
    }
}

thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// Uploads pending attachments one minute after starting and then as often as mail is synced.
pub fn start_auto(service: &Arc<Service>) {
    let svc = service.clone();
    let minutes = Cell::new(u32::MAX);
    glib::timeout_add_seconds_local(60, move || {
        minutes.set(minutes.get().saturating_add(1));
        let c = svc.settings();
        let every = c.mail.sync_minutes;
        if c.storage.enabled && every > 0 && minutes.get() >= every && !RUNNING.get() {
            minutes.set(0);
            RUNNING.set(true);
            let svc = svc.clone();
            glib::spawn_future_local(async move {
                if let Err(e) = run_bg(async move { svc.sync_storage().await }).await {
                    tracing::warn!(error = %e, "S3 storage");
                }
                RUNNING.set(false);
            });
        }
        glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_links() {
        let shared = [base("https://s/b/f.pdf?X=1").to_string()];
        assert!(has_link("Hola\nhttps://s/b/f.pdf?X=2\n", &shared));
        assert!(!has_link("Hola\n> https://s/b/f.pdf?X=2\nhttps://s/b", &shared));
        assert!(!has_link("https://s/b/f.pdf", &[]));
    }

    #[test]
    fn text_of_links() {
        let now = chrono::Utc::now();
        let mut f = SharedFile {
            id: 1,
            key: "k".into(),
            filename: "a.pdf".into(),
            size: 2048,
            url: "https://s/k".into(),
            created_at: now,
            expires_at: None,
        };
        assert_eq!(link_text(&f), "a.pdf (2 KB):\nhttps://s/k\n");
        f.expires_at = Some(now + chrono::Duration::days(7));
        assert!(link_text(&f).contains('7'));
    }
}
