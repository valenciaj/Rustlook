// SPDX-License-Identifier: GPL-3.0-or-later
//! Attachments in the interface: reader bar, opening, saving to disk and embedded images.

use adw::prelude::*;
use base64::Engine;
use gtk::{gio, glib};
use rustlook_core::{Attachment, AttachmentData};
use rustlook_i18n::tr;
use rustlook_service::Service;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// Where the content of an attachment comes from.
#[derive(Clone)]
enum Source {
    /// The database or the S3 storage, by id.
    Stored(Arc<Service>, i64),
    /// Decrypted messages: they never go through the database.
    Memory(Arc<Vec<u8>>),
}

impl Source {
    /// It may have to be downloaded from the storage.
    async fn read(self) -> Result<Vec<u8>, String> {
        match self {
            Source::Stored(service, id) => {
                crate::run_bg(async move {
                    service.attachment_content(id).await.map(|(_, d)| d).map_err(|e| e.to_string())
                })
                .await
            }
            Source::Memory(data) => Ok(data.to_vec()),
        }
    }
}

struct Item {
    name: String,
    size: i64,
    remote: bool,
    source: Source,
}

/// Bar of in-memory attachments (decrypted messages).
pub fn bar_data(list: &[AttachmentData]) -> Option<gtk::Widget> {
    let items = list.iter().filter(|a| a.content_id.is_none()).map(|a| Item {
        name: a.filename.clone().unwrap_or_else(|| "adjunto".into()),
        size: a.data.len() as i64,
        remote: false,
        source: Source::Memory(Arc::new(a.data.clone())),
    });
    items_bar(items.collect())
}

/// Bar with the "real" attachments (not the embedded images).
pub fn bar(service: &Arc<Service>, list: &[Attachment]) -> Option<gtk::Widget> {
    let items = list.iter().filter(|a| a.content_id.is_none()).map(|a| Item {
        name: a.filename.clone().unwrap_or_else(|| "adjunto".into()),
        size: a.size,
        remote: a.remote,
        source: Source::Stored(service.clone(), a.id),
    });
    items_bar(items.collect())
}

fn items_bar(items: Vec<Item>) -> Option<gtk::Widget> {
    if items.is_empty() {
        return None;
    }
    // As wide as the reader: aligned to one side it gets fewer columns than its height was
    // measured for, and the last rows cover the text.
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(4)
        .homogeneous(false)
        .column_spacing(6)
        .row_spacing(6)
        .build();
    for item in items {
        flow.insert(&item_buttons(item), -1);
    }
    Some(flow.upcast())
}

/// The attachment, which opens with a double click, and next to it the button to save it.
fn item_buttons(item: Item) -> gtk::Box {
    let icon = if item.remote { "folder-remote-symbolic" } else { "mail-attachment-symbolic" };
    let content = adw::ButtonContent::builder()
        .icon_name(icon)
        .label(format!("{} ({})", item.name, human_size(item.size)))
        .build();
    let open = gtk::Button::builder()
        .child(&content)
        .tooltip_text(if item.remote {
            tr("Double-click to open (it is in your S3 storage)")
        } else {
            tr("Double-click to open")
        })
        .build();
    let save = gtk::Button::builder()
        .icon_name("document-save-symbolic")
        .tooltip_text(tr("Save attachment"))
        .build();
    let buttons = gtk::Box::builder().css_classes(["linked"]).halign(gtk::Align::Start).build();
    buttons.append(&open);
    buttons.append(&save);

    let (area, name, source) = (buttons.clone(), item.name.clone(), item.source.clone());
    on_open(&open, move |button| {
        let (button, area) = (button.clone(), area.clone());
        let (name, source) = (name.clone(), source.clone());
        glib::spawn_future_local(async move {
            area.set_sensitive(false);
            let data = source.read().await;
            area.set_sensitive(true);
            // Lost while it was disabled.
            button.grab_focus();
            let opened = match data {
                Ok(data) => crate::open_attachment::open(&area, &name, data).await,
                Err(e) => Err(e),
            };
            if let Err(e) = opened {
                failed(&area, tr("Could not open the attachment"), &e);
            }
        });
    });
    let area = buttons.clone();
    save.connect_clicked(move |_| {
        let (area, name, source) = (area.clone(), item.name.clone(), item.source.clone());
        glib::spawn_future_local(async move { save_as(&area, &name, source).await });
    });
    buttons
}

/// Runs `open` on a double click, or with Enter or the space bar.
fn on_open(button: &gtk::Button, open: impl Fn(&gtk::Button) + 'static) {
    let keyboard = Rc::new(Cell::new(false));
    // Only the keyboard and assistive technologies emit `activate`, always before `clicked`.
    let by_keyboard = keyboard.clone();
    button.connect_activate(move |_| by_keyboard.set(true));
    let last = Cell::new(None::<Instant>);
    button.connect_clicked(move |b| {
        let limit = Duration::from_millis(b.settings().gtk_double_click_time().max(0) as u64);
        let double = last.take().is_some_and(|t| t.elapsed() <= limit);
        if keyboard.take() || double {
            open(b);
        } else {
            last.set(Some(Instant::now()));
        }
    });
}

async fn save_as(area: &gtk::Box, name: &str, source: Source) {
    let root = area.root().and_downcast::<gtk::Window>();
    let dialog = gtk::FileDialog::builder().title(tr("Save attachment")).initial_name(name).build();
    let Some(path) = dialog.save_future(root.as_ref()).await.ok().and_then(|f| f.path()) else {
        return;
    };
    area.set_sensitive(false);
    let saved = match source.read().await {
        Ok(data) => {
            crate::run_bg(async move { std::fs::write(path, data).map_err(|e| e.to_string()) })
                .await
        }
        Err(e) => Err(e),
    };
    area.set_sensitive(true);
    if let Err(e) = saved {
        failed(area, tr("Could not save the attachment"), &e);
    }
}

fn failed(parent: &impl IsA<gtk::Widget>, title: &str, error: &str) {
    tracing::error!(error, "{title}");
    let alert = adw::AlertDialog::new(Some(title), Some(error));
    alert.add_response("close", tr("Close"));
    alert.present(Some(parent));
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
    paths.iter().filter_map(|p| read_file(p).ok()).collect()
}

/// Reads a file as an attachment.
pub fn read_file(path: &Path) -> std::io::Result<AttachmentData> {
    let data = std::fs::read(path)
        .inspect_err(|e| tracing::error!(error = %e, path = %path.display(), "could not read"))?;
    Ok(AttachmentData {
        filename: path.file_name().map(|n| n.to_string_lossy().into_owned()),
        content_type: mime_type(path, Some(&data)),
        content_id: None,
        data,
    })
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
