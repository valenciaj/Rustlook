// SPDX-License-Identifier: GPL-3.0-or-later
//! Attachments in the interface: reader bar, saving to disk and embedded images.

use adw::prelude::*;
use base64::Engine;
use gtk::{gio, glib};
use rustlook_core::{Attachment, AttachmentData};
use rustlook_i18n::tr;
use rustlook_service::Service;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn human_size(bytes: i64) -> String {
    let b = bytes as f64;
    if b < 1024.0 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{:.1} MB", b / 1024.0 / 1024.0)
    }
}

/// Replaces `cid:xxx` with `data:` using the message's embedded images.
pub fn inline_images(html: &str, service: &Service, list: &[Attachment]) -> String {
    let mut out = html.to_string();
    for a in list.iter().filter(|a| a.content_id.is_some() && a.content_type.starts_with("image/"))
    {
        // Embedded images are never uploaded to the storage: their content is always here.
        let Ok((_, Some(data))) = service.store().attachment_data(a.id) else { continue };
        let uri = format!(
            "data:{};base64,{}",
            a.content_type,
            base64::engine::general_purpose::STANDARD.encode(data)
        );
        out = out.replace(&format!("cid:{}", a.content_id.as_deref().unwrap_or_default()), &uri);
    }
    out
}

/// Like [`inline_images`], with in-memory attachments (decrypted messages).
pub fn inline_images_data(html: &str, list: &[AttachmentData]) -> String {
    let mut out = html.to_string();
    for a in list.iter().filter(|a| a.content_type.starts_with("image/")) {
        let Some(cid) = &a.content_id else { continue };
        let uri = format!(
            "data:{};base64,{}",
            a.content_type,
            base64::engine::general_purpose::STANDARD.encode(&a.data)
        );
        out = out.replace(&format!("cid:{cid}"), &uri);
    }
    out
}

/// Bar of in-memory attachments (decrypted messages): saved without going through the DB.
pub fn bar_data(list: &[AttachmentData]) -> Option<gtk::Widget> {
    let files: Vec<_> = list.iter().filter(|a| a.content_id.is_none()).cloned().collect();
    if files.is_empty() {
        return None;
    }
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(4)
        .homogeneous(false)
        .halign(gtk::Align::Start)
        .column_spacing(6)
        .row_spacing(6)
        .build();
    for a in files {
        let name = a.filename.clone().unwrap_or_else(|| "adjunto".into());
        let content = adw::ButtonContent::builder()
            .icon_name("mail-attachment-symbolic")
            .label(format!("{name} ({})", human_size(a.data.len() as i64)))
            .build();
        let button = gtk::Button::builder()
            .child(&content)
            .tooltip_text(tr("Save attachment"))
            .css_classes(["pill"])
            .build();
        button.connect_clicked(move |b| {
            let dialog =
                gtk::FileDialog::builder().title(tr("Save attachment")).initial_name(&name).build();
            let root = b.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            let data = a.data.clone();
            dialog.save(root.as_ref(), gio::Cancellable::NONE, move |res| {
                let Some(path) = res.ok().and_then(|f| f.path()) else { return };
                if let Err(e) = std::fs::write(&path, &data) {
                    tracing::error!(error = %e, path = %path.display(), "could not save the attachment");
                }
            });
        });
        flow.insert(&button, -1);
    }
    Some(flow.upcast())
}

/// Row of buttons with the "real" attachments (not the embedded images).
pub fn bar(service: &Arc<Service>, list: &[Attachment]) -> Option<gtk::Widget> {
    let files: Vec<_> = list.iter().filter(|a| a.content_id.is_none()).cloned().collect();
    if files.is_empty() {
        return None;
    }
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(4)
        .homogeneous(false)
        .halign(gtk::Align::Start)
        .column_spacing(6)
        .row_spacing(6)
        .build();
    for a in files {
        let name = a.filename.clone().unwrap_or_else(|| "adjunto".into());
        let content = adw::ButtonContent::builder()
            .icon_name(if a.remote { "folder-remote-symbolic" } else { "mail-attachment-symbolic" })
            .label(format!("{name} ({})", human_size(a.size)))
            .build();
        let button = gtk::Button::builder()
            .child(&content)
            .tooltip_text(if a.remote {
                tr("Save attachment (it is in your S3 storage)")
            } else {
                tr("Save attachment")
            })
            .css_classes(["pill"])
            .build();
        let svc = service.clone();
        button.connect_clicked(move |b| save(b, &svc, a.id, &name));
        flow.insert(&button, -1);
    }
    Some(flow.upcast())
}

fn save(widget: &gtk::Button, service: &Arc<Service>, id: i64, name: &str) {
    let dialog = gtk::FileDialog::builder().title(tr("Save attachment")).initial_name(name).build();
    let root = widget.root().and_then(|r| r.downcast::<gtk::Window>().ok());
    let (svc, button) = (service.clone(), widget.clone());
    dialog.save(root.as_ref(), gio::Cancellable::NONE, move |res| {
        let Some(path) = res.ok().and_then(|f| f.path()) else { return };
        // It may have to be downloaded from the storage.
        button.set_sensitive(false);
        glib::spawn_future_local(async move {
            let saved = crate::run_bg(async move {
                let (_, data) = svc.attachment_content(id).await.map_err(|e| e.to_string())?;
                std::fs::write(&path, data).map_err(|e| e.to_string())
            })
            .await;
            button.set_sensitive(true);
            if let Err(e) = saved {
                tracing::error!(error = %e, "could not save the attachment");
                let alert =
                    adw::AlertDialog::new(Some(tr("Could not save the attachment")), Some(&e));
                alert.add_response("close", tr("Close"));
                alert.present(Some(&button));
            }
        });
    });
}

/// Asks the user for files and gives their paths.
pub fn pick_paths(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    done: impl Fn(Vec<PathBuf>) + 'static,
) {
    let dialog = gtk::FileDialog::builder().title(title).build();
    let root = parent.root().and_then(|r| r.downcast::<gtk::Window>().ok());
    dialog.open_multiple(root.as_ref(), gio::Cancellable::NONE, move |res| {
        let Ok(files) = res else { return };
        let paths = (0..files.n_items())
            .filter_map(|i| files.item(i).and_downcast::<gio::File>()?.path())
            .collect();
        glib::idle_add_local_once(move || done(paths));
    });
}

/// MIME type of a file, from its name and, if given, its content.
pub fn mime_type(path: &Path, data: Option<&[u8]>) -> String {
    let (ct, _) = gio::content_type_guess(Some(path), data);
    gio::content_type_get_mime_type(&ct)
        .map(|m| m.to_string())
        .unwrap_or_else(|| "application/octet-stream".into())
}

/// Asks the user for files and returns them as attachments ready to send.
pub fn pick_files(parent: &impl IsA<gtk::Widget>, done: impl Fn(Vec<AttachmentData>) + 'static) {
    pick_paths(parent, tr("Attach files"), move |paths| done(read_files(paths)));
}

/// Reads files as attachments. Those that cannot be read are left out.
pub fn read_files(paths: Vec<PathBuf>) -> Vec<AttachmentData> {
    let mut out = Vec::new();
    for path in paths {
        match std::fs::read(&path) {
            Ok(data) => out.push(AttachmentData {
                filename: path.file_name().map(|n| n.to_string_lossy().into_owned()),
                content_type: mime_type(&path, Some(&data)),
                content_id: None,
                data,
            }),
            Err(e) => tracing::error!(error = %e, path = %path.display(), "could not read"),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(2048), "2 KB");
        assert_eq!(human_size(3 * 1024 * 1024 + 100_000), "3.1 MB");
    }
}
