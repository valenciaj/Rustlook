// SPDX-License-Identifier: GPL-3.0-or-later
//! Ventana de redacción (nuevo mensaje y respuesta).

use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::AttachmentData;
use rustlook_core::{Address, MessageSummary, OutgoingMessage, parse_address_list};
use rustlook_service::Service;
use std::cell::{Cell, RefCell};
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
        // RFC 5322: References del original más su Message-ID, para mantener el hilo.
        references: m.references.iter().cloned().chain(m.message_id.clone()).collect(),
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

/// Muestra el redactor. `on_sent` recibe el aviso que mostrar tras enviar o programar.
/// `draft_id` es el Message-ID del borrador que se está editando, si lo hay.
pub fn present(
    parent: &impl IsA<gtk::Widget>,
    service: &Arc<Service>,
    account_id: i64,
    draft: OutgoingMessage,
    draft_id: Option<String>,
    on_sent: impl Fn(adw::Toast) + 'static,
) {
    present_dyn(parent.as_ref(), service, account_id, draft, draft_id, Rc::new(on_sent));
}

fn present_dyn(
    parent: &gtk::Widget,
    service: &Arc<Service>,
    account_id: i64,
    draft: OutgoingMessage,
    draft_id: Option<String>,
    on_sent: Rc<dyn Fn(adw::Toast)>,
) {
    let parent_widget: gtk::Widget = parent.clone();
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
    for row in [&to, &cc, &bcc] {
        crate::recipients::attach(row, service);
    }

    let buffer = gtk::TextBuffer::new(None);
    // Firma de la cuenta: en mensajes nuevos y respuestas, no al reabrir un borrador.
    let signature = service.store().account(account_id).ok().and_then(|a| a.signature);
    match (&draft_id, &signature) {
        (None, Some(sig)) => {
            buffer.set_text(&format!("{}{}", signature_block(sig), draft.body_text))
        }
        _ => buffer.set_text(&draft.body_text),
    }
    // Lo que se escriba o inserte (plantillas) va encima de la firma y de la cita.
    buffer.place_cursor(&buffer.start_iter());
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
    let title = match (&draft.in_reply_to, &draft_id) {
        (Some(_), _) => "Responder",
        (None, Some(_)) => "Borrador",
        _ => "Mensaje nuevo",
    };
    let window_title = adw::WindowTitle::new(title, "");
    let header = adw::HeaderBar::builder().title_widget(&window_title).build();
    header.pack_end(&send);
    let attach = gtk::Button::builder()
        .icon_name("mail-attachment-symbolic")
        .tooltip_text("Adjuntar archivos")
        .build();
    header.pack_start(&attach);
    let templates = gtk::MenuButton::builder()
        .icon_name("insert-text-symbolic")
        .tooltip_text("Plantillas")
        .build();
    header.pack_start(&templates);
    // Firmar y cifrar (OpenPGP o S/MIME, según la cuenta).
    let sign = gtk::ToggleButton::builder().icon_name("document-edit-symbolic").build();
    let encrypt = gtk::ToggleButton::builder().icon_name("channel-secure-symbolic").build();
    header.pack_end(&encrypt);
    header.pack_end(&sign);
    // Enviar más tarde y «recordarme si no contestan».
    let later = crate::send_later::ComposeOptions::build(service);
    header.pack_end(&later.button);
    {
        let (send, later2) = (send.clone(), Rc::downgrade(&later));
        later.connect_changed(move || {
            let Some(l) = later2.upgrade() else { return };
            send.set_label(if l.send_at().is_some() { "Programar" } else { "Enviar" });
        });
    }
    let method = Rc::new(Cell::new(rustlook_core::CryptoMethod::Pgp));
    apply_crypto_defaults(service, account_id, &sign, &encrypt, &method);
    {
        let popover = gtk::Popover::new();
        templates.set_popover(Some(&popover));
        let (svc, subject, buffer) = (service.clone(), subject.clone(), buffer.clone());
        let sig = signature.clone();
        popover.connect_show(move |p| {
            p.set_child(Some(&templates_menu(p, &svc, &subject, &buffer, sig.as_deref())));
        });
    }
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

    // Lee el formulario. Para borradores, una dirección mal escrita no impide guardar.
    let collect: Rc<dyn Fn(bool) -> rustlook_core::Result<OutgoingMessage>> = {
        let (to, cc, bcc, subject, buffer, attached) = (
            to.clone(),
            cc.clone(),
            bcc.clone(),
            subject.clone(),
            buffer.clone(),
            attached.clone(),
        );
        let (in_reply_to, references) = (draft.in_reply_to.clone(), draft.references.clone());
        let (sign, encrypt, method) = (sign.clone(), encrypt.clone(), method.clone());
        Rc::new(move |strict: bool| {
            let addr = |e: &adw::EntryRow| match parse_address_list(&e.text()) {
                Ok(l) => Ok(l),
                Err(_) if !strict => Ok(Vec::new()),
                Err(err) => Err(err),
            };
            Ok(OutgoingMessage {
                to: addr(&to)?,
                cc: addr(&cc)?,
                bcc: addr(&bcc)?,
                subject: subject.text().to_string(),
                body_text: buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string(),
                in_reply_to: in_reply_to.clone(),
                references: references.clone(),
                attachments: attached.borrow().clone(),
                security: rustlook_core::SecurityRequest {
                    sign: sign.is_active(),
                    encrypt: encrypt.is_active(),
                    method: method.get(),
                },
            })
        })
    };

    // Estado del borrador: cambios sin guardar, guardado en curso y enviado.
    let state = Rc::new(DraftState {
        id: RefCell::new(draft_id),
        account: Cell::new(account_id),
        dirty: Cell::new(false),
        saving: Cell::new(false),
        sent: Cell::new(false),
    });
    // «De»: solo si hay varias cuentas.
    let accounts = service.store().accounts().unwrap_or_default();
    if accounts.len() > 1 {
        let names: Vec<String> =
            accounts.iter().map(|a| format!("{} <{}>", a.display_name, a.email)).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let from = adw::ComboRow::builder()
            .title("De")
            .model(&gtk::StringList::new(&names))
            .selected(accounts.iter().position(|a| a.id == account_id).unwrap_or(0) as u32)
            .build();
        fields.prepend(&from);
        let (st, svc) = (state.clone(), service.clone());
        let buffer = buffer.clone();
        let (sign, encrypt, method) = (sign.clone(), encrypt.clone(), method.clone());
        from.connect_selected_notify(move |row| {
            let Some(a) = accounts.get(row.selected() as usize) else { return };
            apply_crypto_defaults(&svc, a.id, &sign, &encrypt, &method);
            let old = st.account.replace(a.id);
            swap_signature(&buffer, &accounts, old, a);
            // El borrador vive en la carpeta Borradores de la cuenta: se mueve a la nueva.
            if let Some(id) = st.id.borrow_mut().take() {
                discard(&svc, old, id);
            }
            st.dirty.set(true);
        });
    }
    {
        let st = state.clone();
        buffer.connect_changed(move |_| st.dirty.set(true));
        for row in [&to, &cc, &bcc, &subject] {
            let st = state.clone();
            row.connect_changed(move |_| st.dirty.set(true));
        }
    }
    {
        // Añadir o quitar adjuntos cambia los hijos del FlowBox.
        let st = state.clone();
        let model = att_box.observe_children();
        model.connect_items_changed(move |_, _, _, _| st.dirty.set(true));
    }
    let save: Rc<dyn Fn()> = {
        let (svc, st, collect, wt) =
            (service.clone(), state.clone(), collect.clone(), window_title.clone());
        Rc::new(move || {
            if !st.dirty.get() || st.saving.get() || st.sent.get() {
                return;
            }
            let Ok(out) = collect(false) else { return };
            st.dirty.set(false);
            st.saving.set(true);
            wt.set_subtitle("Guardando borrador…");
            let (svc, st, wt) = (svc.clone(), st.clone(), wt.clone());
            let id = st.id.borrow().clone();
            let svc2 = svc.clone();
            let account_id = st.account.get();
            glib::spawn_future_local(async move {
                let res = run_bg(async move {
                    svc.save_draft(account_id, &out, id.as_deref()).await.map_err(|e| e.to_string())
                })
                .await;
                st.saving.set(false);
                match res {
                    Ok(new_id) => {
                        let time = chrono::Local::now().format("%H:%M");
                        wt.set_subtitle(&format!("Borrador guardado a las {time}"));
                        // Si se envió mientras se guardaba, el borrador sobra.
                        // Igual si se cambió de remitente: se guardará en la otra cuenta.
                        if st.sent.get() || st.account.get() != account_id {
                            discard(&svc2, account_id, new_id);
                        } else {
                            *st.id.borrow_mut() = Some(new_id);
                        }
                    }
                    Err(e) => {
                        st.dirty.set(true);
                        wt.set_subtitle(&format!("No se pudo guardar el borrador: {e}"));
                    }
                }
            });
        })
    };
    let autosave = service.settings().compose.autosave_seconds;
    if autosave > 0 {
        let save = save.clone();
        let weak = dialog.downgrade();
        glib::timeout_add_seconds_local(autosave, move || {
            if weak.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            save();
            glib::ControlFlow::Continue
        });
    }
    {
        let save = save.clone();
        dialog.connect_closed(move |_| save());
    }

    let (svc, d) = (service.clone(), dialog.clone());
    let st = state.clone();
    send.connect_clicked(move |btn| {
        let out = match collect(true).and_then(|o| o.validate().map(|_| o)) {
            Ok(o) => o,
            Err(e) => {
                error.set_label(&e.to_string());
                error.set_visible(true);
                return;
            }
        };
        let send_at = later.send_at();
        let follow_up_days = later.follow_up_days();
        if send_at.is_some_and(|t| t <= chrono::Utc::now()) {
            error.set_label("La hora de envío ya ha pasado");
            error.set_visible(true);
            return;
        }
        let label = btn.label().map(|l| l.to_string()).unwrap_or_default();
        btn.set_sensitive(false);
        btn.set_label(if send_at.is_some() { "Programando…" } else { "Enviando…" });
        let (svc, d, btn, error, on_sent, st) =
            (svc.clone(), d.clone(), btn.clone(), error.clone(), on_sent.clone(), st.clone());
        let svc2 = svc.clone();
        let parent = parent_widget.clone();
        let account_id = st.account.get();
        glib::spawn_future_local(async move {
            let out2 = out.clone();
            let res = run_bg(async move {
                match send_at {
                    Some(at) => {
                        let new = rustlook_core::NewScheduled {
                            send_at: at,
                            message: out2,
                            follow_up_days,
                        };
                        svc.schedule_message(account_id, &new).await.map(|s| (Some(s), None))
                    }
                    None => svc.send_or_delay(account_id, &out2, follow_up_days).await,
                }
                .map_err(|e| e.to_string())
            })
            .await;
            match res {
                Ok((scheduled, report)) => {
                    st.sent.set(true);
                    if let Some(id) = st.id.borrow_mut().take() {
                        discard(&svc2, account_id, id);
                    }
                    d.close();
                    let toast = match (scheduled, report) {
                        // Programado para más tarde.
                        (Some(s), _) if send_at.is_some() => adw::Toast::builder()
                            .title(format!("Se enviará {}", crate::send_later::when(s.send_at)))
                            .button_label("Ver")
                            .action_name("app.scheduled")
                            .build(),
                        // Retenido unos segundos para poder deshacerlo.
                        (Some(s), _) => {
                            let secs = svc2.settings().send_later.undo_seconds;
                            crate::send_later::run_after(&svc2, secs);
                            let t = adw::Toast::builder()
                                .title("Enviando…")
                                .button_label("Deshacer")
                                .timeout(secs.max(1))
                                .build();
                            let (svc, parent) = (svc2.clone(), parent.clone());
                            t.connect_button_clicked(move |_| match svc.cancel_scheduled(s.id) {
                                Ok(msg) => present_dyn(
                                    &parent,
                                    &svc,
                                    s.account_id,
                                    msg,
                                    None,
                                    Rc::new(|_| {}),
                                ),
                                Err(e) => {
                                    tracing::warn!(error = %e, "no se pudo deshacer el envío")
                                }
                            });
                            t
                        }
                        (None, Some(r)) if r.saved_to_sent => adw::Toast::new("Mensaje enviado"),
                        _ => adw::Toast::new("Mensaje enviado (no se pudo guardar en Enviados)"),
                    };
                    on_sent(toast);
                }
                Err(e) => {
                    error.set_label(&format!("No se pudo enviar: {e}"));
                    error.set_visible(true);
                    btn.set_sensitive(true);
                    btn.set_label(&label);
                }
            }
        });
    });

    dialog.present(Some(parent));
}

struct DraftState {
    id: RefCell<Option<String>>,
    /// Cuenta remitente (se puede cambiar en «De» si hay varias).
    account: Cell<i64>,
    dirty: Cell<bool>,
    saving: Cell<bool>,
    sent: Cell<bool>,
}

/// Borra el borrador en segundo plano; si falla, queda en Borradores sin más.
fn discard(svc: &Arc<Service>, account_id: i64, id: String) {
    let svc = svc.clone();
    glib::spawn_future_local(async move {
        let _ =
            run_bg(
                async move { svc.discard_draft(account_id, &id).await.map_err(|e| e.to_string()) },
            )
            .await;
    });
}

/// Bloque de firma con el separador estándar «-- ».
fn signature_block(sig: &str) -> String {
    format!("\n\n-- \n{sig}")
}

/// Al cambiar de remitente, cambia la firma de la cuenta anterior por la nueva.
fn swap_signature(
    buffer: &gtk::TextBuffer,
    accounts: &[rustlook_core::Account],
    old: i64,
    new: &rustlook_core::Account,
) {
    let old_sig = accounts.iter().find(|a| a.id == old).and_then(|a| a.signature.as_deref());
    let Some(old_sig) = old_sig else { return };
    let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
    let new_block = new.signature.as_deref().map(signature_block).unwrap_or_default();
    let replaced = text.replacen(&signature_block(old_sig), &new_block, 1);
    if replaced != text {
        buffer.set_text(&replaced);
    }
}

/// Lista de plantillas: pulsar una la inserta; también guardar la actual.
fn templates_menu(
    popover: &gtk::Popover,
    service: &Arc<Service>,
    subject: &adw::EntryRow,
    buffer: &gtk::TextBuffer,
    signature: Option<&str>,
) -> gtk::Box {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .width_request(280)
        .build();
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    let templates = service.store().templates().unwrap_or_default();
    if templates.is_empty() {
        content.append(
            &gtk::Label::builder()
                .label("Aún no hay plantillas")
                .css_classes(["dim-label"])
                .margin_top(6)
                .build(),
        );
    }
    for t in &templates {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.append(
            &gtk::Label::builder()
                .label(&t.name)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Borrar plantilla")
            .css_classes(["flat", "circular"])
            .build();
        let (svc, p, id) = (service.clone(), popover.clone(), t.id);
        delete.connect_clicked(move |_| {
            let _ = svc.store().delete_template(id);
            p.popdown();
        });
        row.append(&delete);
        list.append(&row);
    }
    {
        let (p, subject, buffer) = (popover.clone(), subject.clone(), buffer.clone());
        list.connect_row_activated(move |_, row| {
            let Some(t) = templates.get(row.index() as usize) else { return };
            if subject.text().is_empty() {
                subject.set_text(&t.subject);
            }
            buffer.insert_at_cursor(&t.body);
            p.popdown();
        });
    }
    content.append(&list);
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let name = gtk::Entry::builder().placeholder_text("Nombre de la plantilla").build();
    let save = gtk::Button::builder().label("Guardar este mensaje como plantilla").build();
    {
        let (svc, p, subject, buffer, name) =
            (service.clone(), popover.clone(), subject.clone(), buffer.clone(), name.clone());
        let sig = signature.map(signature_block);
        save.connect_clicked(move |_| {
            let mut body = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
            if let Some(sig) = &sig {
                body = body.replacen(sig, "", 1);
            }
            match svc.store().save_template(&name.text(), &subject.text(), body.trim_end()) {
                Ok(_) => p.popdown(),
                Err(e) => name.set_placeholder_text(Some(&e.to_string())),
            }
        });
    }
    content.append(&name);
    content.append(&save);
    content
}

/// Pone los botones de firmar y cifrar como diga la cuenta. Sin clave propia
/// para su sistema quedan desactivados.
fn apply_crypto_defaults(
    service: &Arc<Service>,
    account_id: i64,
    sign: &gtk::ToggleButton,
    encrypt: &gtk::ToggleButton,
    method: &Cell<rustlook_core::CryptoMethod>,
) {
    use rustlook_core::CryptoMethod;
    let c = service.store().account_crypto(account_id).unwrap_or_default();
    let has_key = match c.method {
        CryptoMethod::Pgp => c.pgp_key_id.is_some(),
        CryptoMethod::Smime => c.smime_key_id.is_some(),
    };
    let name = match c.method {
        CryptoMethod::Pgp => "OpenPGP",
        CryptoMethod::Smime => "S/MIME",
    };
    method.set(c.method);
    sign.set_active(has_key && c.sign_by_default);
    encrypt.set_active(has_key && c.encrypt_by_default);
    sign.set_sensitive(has_key);
    encrypt.set_sensitive(has_key);
    let (st, et) = if has_key {
        (format!("Firmar ({name})"), format!("Cifrar ({name})"))
    } else {
        let hint = "Crea o elige una clave en Preferencias → Cifrado";
        (format!("Firmar: {hint}"), format!("Cifrar: {hint}"))
    };
    sign.set_tooltip_text(Some(&st));
    encrypt.set_tooltip_text(Some(&et));
}
