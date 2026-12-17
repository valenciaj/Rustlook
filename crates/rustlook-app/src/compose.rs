// SPDX-License-Identifier: GPL-3.0-or-later
//! Ventana de redacción (nuevo mensaje y respuesta).

use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::AttachmentData;
use rustlook_core::{Address, MessageSummary, OutgoingMessage, parse_address_list};
use rustlook_service::Service;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Pinta la lista de adjuntos del redactor, cada uno con su botón de quitar.
fn refresh_attachments(flow: &gtk::FlowBox, list: &Rc<RefCell<Vec<AttachmentData>>>) {
    flow.remove_all();
    for (i, a) in list.borrow().iter().enumerate() {
        let name = a.filename.clone().unwrap_or_else(|| "adjunto".into());
        let label = format!("{name} ({})", crate::attachments::human_size(a.data.len() as i64));
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        b.append(&gtk::Image::from_icon_name("mail-attachment-symbolic"));
        b.append(&gtk::Label::new(Some(&label)));
        let remove = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Quitar")
            .css_classes(["flat", "circular"])
            .build();
        let (flow2, list2) = (flow.clone(), list.clone());
        remove.connect_clicked(move |_| {
            list2.borrow_mut().remove(i);
            refresh_attachments(&flow2, &list2);
        });
        b.append(&remove);
        flow.insert(&b, -1);
    }
}

/// Rellena una respuesta a `m` con el texto citado.
pub fn reply_to(m: &MessageSummary, body: &str) -> OutgoingMessage {
    let subject = if m.subject.to_lowercase().starts_with("re:") {
        m.subject.clone()
    } else {
        format!("Re: {}", m.subject)
    };
    let who = m
        .from
        .as_ref()
        .map(|a| a.name.clone().unwrap_or_else(|| a.email.clone()))
        .unwrap_or_default();
    let date = m.date.with_timezone(&chrono::Local).format("%d/%m/%Y a las %H:%M");
    let quoted = body.lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n");
    OutgoingMessage {
        to: m.from.clone().into_iter().collect(),
        subject,
        body_text: format!("\n\nEl {date}, {who} escribió:\n{quoted}\n"),
        in_reply_to: m.message_id.clone(),
        references: m.message_id.clone().into_iter().collect(),
        ..Default::default()
    }
}

fn fmt_list(list: &[Address]) -> String {
    list.iter()
        .map(|a| match &a.name {
            Some(n) => format!("{n} <{}>", a.email),
            None => a.email.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Muestra el redactor. `on_sent` se llama tras un envío correcto.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    account_id: i64,
    draft: OutgoingMessage,
    on_sent: impl Fn(String) + 'static,
) {
    let to = adw::EntryRow::builder().title("Para").text(fmt_list(&draft.to)).build();
    let cc = adw::EntryRow::builder().title("CC").text(fmt_list(&draft.cc)).build();
    let bcc = adw::EntryRow::builder().title("CCO").text(fmt_list(&draft.bcc)).build();
    let subject = adw::EntryRow::builder().title("Asunto").text(&draft.subject).build();
    let fields = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    for row in [&to, &cc, &bcc, &subject] {
        fields.append(row);
    }

    let buffer = gtk::TextBuffer::new(None);
    buffer.set_text(&draft.body_text);
    let body = gtk::TextView::builder()
        .buffer(&buffer)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .vexpand(true)
        .build();
    body.add_css_class("card");

    let error =
        gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["error"]).visible(false).build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&fields);
    content.append(&gtk::ScrolledWindow::builder().child(&body).vexpand(true).build());
    let attached: Rc<RefCell<Vec<AttachmentData>>> =
        Rc::new(RefCell::new(draft.attachments.clone()));
    let att_box = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(6)
        .row_spacing(6)
        .build();
    content.append(&att_box);
    refresh_attachments(&att_box, &attached);
    content.append(&error);

    let send = gtk::Button::builder().label("Enviar").css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::new();
    header.pack_end(&send);
    let attach = gtk::Button::builder()
        .icon_name("mail-attachment-symbolic")
        .tooltip_text("Adjuntar archivos")
        .build();
    header.pack_start(&attach);
    {
        let (att_box, attached) = (att_box.clone(), attached.clone());
        attach.connect_clicked(move |b| {
            let (att_box, attached) = (att_box.clone(), attached.clone());
            crate::attachments::pick_files(b, move |files| {
                attached.borrow_mut().extend(files);
                refresh_attachments(&att_box, &attached);
            });
        });
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&content));

    let title = if draft.in_reply_to.is_some() { "Responder" } else { "Mensaje nuevo" };
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(640)
        .content_height(620)
        .child(&view)
        .build();

    // Cursor al principio en respuestas (encima de la cita), en "Para" si es nuevo.
    if draft.in_reply_to.is_some() {
        buffer.place_cursor(&buffer.start_iter());
        body.grab_focus();
    } else {
        to.grab_focus();
    }

    let (svc, d) = (service.clone(), dialog.clone());
    let on_sent = std::rc::Rc::new(on_sent);
    send.connect_clicked(move |btn| {
        let parsed = (|| {
            Ok::<_, rustlook_core::Error>(OutgoingMessage {
                to: parse_address_list(&to.text())?,
                cc: parse_address_list(&cc.text())?,
                bcc: parse_address_list(&bcc.text())?,
                subject: subject.text().to_string(),
                body_text: buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string(),
                in_reply_to: draft.in_reply_to.clone(),
                references: draft.references.clone(),
                attachments: attached.borrow().clone(),
            })
        })();
        let out = match parsed.and_then(|o| o.validate().map(|_| o)) {
            Ok(o) => o,
            Err(e) => {
                error.set_label(&e.to_string());
                error.set_visible(true);
                return;
            }
        };
        btn.set_sensitive(false);
        btn.set_label("Enviando…");
        let (svc, d, btn, error, on_sent) =
            (svc.clone(), d.clone(), btn.clone(), error.clone(), on_sent.clone());
        glib::spawn_future_local(async move {
            let res = run_bg(async move {
                svc.send_message(account_id, &out).await.map_err(|e| e.to_string())
            })
            .await;
            match res {
                Ok(r) => {
                    d.close();
                    on_sent(if r.saved_to_sent {
                        "Mensaje enviado".into()
                    } else {
                        "Mensaje enviado (no se pudo guardar en Enviados)".into()
                    });
                }
                Err(e) => {
                    error.set_label(&format!("No se pudo enviar: {e}"));
                    error.set_visible(true);
                    btn.set_sensitive(true);
                    btn.set_label("Enviar");
                }
            }
        });
    });

    dialog.present(Some(parent));
}
