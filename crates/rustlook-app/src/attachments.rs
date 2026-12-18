// SPDX-License-Identifier: GPL-3.0-or-later
//! Adjuntos en la interfaz: barra del lector, guardar en disco e imágenes incrustadas.

use adw::prelude::*;
use base64::Engine;
use gtk::{gio, glib};
use rustlook_core::{Attachment, AttachmentData};
use rustlook_service::Service;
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

/// Sustituye `cid:xxx` por `data:` con las imágenes incrustadas del mensaje.
pub fn inline_images(html: &str, service: &Service, list: &[Attachment]) -> String {
    let mut out = html.to_string();
    for a in list.iter().filter(|a| a.content_id.is_some() && a.content_type.starts_with("image/"))
    {
        let Ok((_, data)) = service.store().attachment_data(a.id) else { continue };
        let uri = format!(
            "data:{};base64,{}",
            a.content_type,
            base64::engine::general_purpose::STANDARD.encode(data)
        );
        out = out.replace(&format!("cid:{}", a.content_id.as_deref().unwrap_or_default()), &uri);
    }
    out
}

/// Como [`inline_images`], con adjuntos en memoria (mensajes descifrados).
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

/// Barra de adjuntos en memoria (mensajes descifrados): se guardan sin pasar por la BD.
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
            .tooltip_text("Guardar adjunto")
            .css_classes(["pill"])
            .build();
        button.connect_clicked(move |b| {
            let dialog =
                gtk::FileDialog::builder().title("Guardar adjunto").initial_name(&name).build();
            let root = b.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            let data = a.data.clone();
            dialog.save(root.as_ref(), gio::Cancellable::NONE, move |res| {
                let Some(path) = res.ok().and_then(|f| f.path()) else { return };
                if let Err(e) = std::fs::write(&path, &data) {
                    tracing::error!(error = %e, path = %path.display(), "no se pudo guardar el adjunto");
                }
            });
        });
        flow.insert(&button, -1);
    }
    Some(flow.upcast())
}

/// Fila de botones con los adjuntos "de verdad" (no las imágenes incrustadas).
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
            .icon_name("mail-attachment-symbolic")
            .label(format!("{name} ({})", human_size(a.size)))
            .build();
        let button = gtk::Button::builder()
            .child(&content)
            .tooltip_text("Guardar adjunto")
            .css_classes(["pill"])
            .build();
        let svc = service.clone();
        button.connect_clicked(move |b| save(b, &svc, a.id, &name));
        flow.insert(&button, -1);
    }
    Some(flow.upcast())
}

fn save(widget: &gtk::Button, service: &Arc<Service>, id: i64, name: &str) {
    let dialog = gtk::FileDialog::builder().title("Guardar adjunto").initial_name(name).build();
    let root = widget.root().and_then(|r| r.downcast::<gtk::Window>().ok());
    let svc = service.clone();
    dialog.save(root.as_ref(), gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else { return };
        let Some(path) = file.path() else { return };
        match svc.store().attachment_data(id) {
            Ok((_, data)) => {
                if let Err(e) = std::fs::write(&path, data) {
                    tracing::error!(error = %e, path = %path.display(), "no se pudo guardar el adjunto");
                }
            }
            Err(e) => tracing::error!(error = %e, "adjunto no encontrado"),
        }
    });
}

/// Pide ficheros al usuario y los devuelve como adjuntos listos para enviar.
pub fn pick_files(parent: &impl IsA<gtk::Widget>, done: impl Fn(Vec<AttachmentData>) + 'static) {
    let dialog = gtk::FileDialog::builder().title("Adjuntar archivos").build();
    let root = parent.root().and_then(|r| r.downcast::<gtk::Window>().ok());
    dialog.open_multiple(root.as_ref(), gio::Cancellable::NONE, move |res| {
        let Ok(files) = res else { return };
        let mut out = Vec::new();
        for i in 0..files.n_items() {
            let Some(file) = files.item(i).and_then(|o| o.downcast::<gio::File>().ok()) else {
                continue;
            };
            let Some(path) = file.path() else { continue };
            match std::fs::read(&path) {
                Ok(data) => {
                    let (ct, _) = gio::content_type_guess(Some(&path), Some(data.as_slice()));
                    let mime = gio::content_type_get_mime_type(&ct)
                        .map(|m| m.to_string())
                        .unwrap_or_else(|| "application/octet-stream".into());
                    out.push(AttachmentData {
                        filename: path.file_name().map(|n| n.to_string_lossy().into_owned()),
                        content_type: mime,
                        content_id: None,
                        data,
                    });
                }
                Err(e) => tracing::error!(error = %e, path = %path.display(), "no se pudo leer"),
            }
        }
        glib::idle_add_local_once(move || done(out));
    });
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
