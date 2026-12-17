// SPDX-License-Identifier: GPL-3.0-or-later
//! Diálogo de alta y edición de cuenta IMAP/SMTP.

use crate::{run_bg, show_main};
use adw::prelude::*;
use rustlook_core::{Account, NewAccount, Security, ServerConfig};
use rustlook_service::Service;
use std::sync::Arc;

struct ServerRows {
    host: adw::EntryRow,
    port: adw::SpinRow,
    security: adw::ComboRow,
}

impl ServerRows {
    fn new(group: &adw::PreferencesGroup, default_port: f64, default_security: u32) -> Self {
        let host = adw::EntryRow::builder().title("Servidor").build();
        let port = adw::SpinRow::with_range(1.0, 65535.0, 1.0);
        port.set_title("Puerto");
        port.set_value(default_port);
        let security = adw::ComboRow::builder()
            .title("Seguridad")
            .model(&gtk::StringList::new(&["TLS", "STARTTLS"]))
            .selected(default_security)
            .build();
        group.add(&host);
        group.add(&port);
        group.add(&security);
        Self { host, port, security }
    }

    fn fill(&self, c: &ServerConfig) {
        self.host.set_text(&c.host);
        self.port.set_value(c.port.into());
        self.security.set_selected(match c.security {
            Security::Tls => 0,
            Security::Starttls => 1,
        });
    }

    fn config(&self, username: &str) -> ServerConfig {
        ServerConfig {
            host: self.host.text().trim().to_string(),
            port: self.port.value() as u16,
            security: if self.security.selected() == 0 {
                Security::Tls
            } else {
                Security::Starttls
            },
            username: username.to_string(),
        }
    }
}

/// Alta de cuenta (`existing` = `None`) o edición de una existente.
/// Al guardar, vuelve a montar la ventana principal.
pub fn present(window: &adw::ApplicationWindow, service: &Arc<Service>, existing: Option<Account>) {
    let page = adw::PreferencesPage::new();

    let account = adw::PreferencesGroup::builder().title("Cuenta").build();
    let name = adw::EntryRow::builder().title("Nombre").build();
    let email = adw::EntryRow::builder().title("Email").build();
    let username = adw::EntryRow::builder().title("Usuario (si no es el email)").build();
    let password = adw::PasswordEntryRow::builder().title("Contraseña").build();
    for row in [
        name.upcast_ref::<gtk::Widget>(),
        email.upcast_ref(),
        username.upcast_ref(),
        password.upcast_ref(),
    ] {
        account.add(row);
    }
    page.add(&account);

    let imap_group = adw::PreferencesGroup::builder().title("Entrada (IMAP)").build();
    let imap = ServerRows::new(&imap_group, 993.0, 0);
    page.add(&imap_group);
    let smtp_group = adw::PreferencesGroup::builder().title("Salida (SMTP)").build();
    let smtp = ServerRows::new(&smtp_group, 587.0, 1);
    page.add(&smtp_group);

    let sig_group = adw::PreferencesGroup::builder()
        .title("Firma")
        .description("Se añade al final de los mensajes que escribas desde esta cuenta.")
        .build();
    let sig_buffer = gtk::TextBuffer::new(None);
    let sig_view = gtk::TextView::builder()
        .buffer(&sig_buffer)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .height_request(80)
        .css_classes(["card"])
        .build();
    sig_group.add(&sig_view);
    page.add(&sig_group);

    // ---------- Respuesta automática ----------
    let ar_group = adw::PreferencesGroup::builder()
        .title("Respuesta automática")
        .description(
            "Contesta al correo nuevo mientras Rustlook está abierto. No responde a listas \
             ni a mensajes automáticos, y como mucho una vez cada 4 días por remitente.",
        )
        .build();
    let ar_enabled = adw::SwitchRow::builder().title("Activada").build();
    let ar_subject = adw::EntryRow::builder().title("Asunto (vacío: «Re: …» del original)").build();
    let ar_until = adw::EntryRow::builder().title("Hasta el día (AAAA-MM-DD, opcional)").build();
    let ar_buffer = gtk::TextBuffer::new(None);
    let ar_view = gtk::TextView::builder()
        .buffer(&ar_buffer)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .height_request(80)
        .css_classes(["card"])
        .margin_top(12)
        .build();
    ar_group.add(&ar_enabled);
    ar_group.add(&ar_subject);
    ar_group.add(&ar_until);
    ar_group.add(&ar_view);
    page.add(&ar_group);

    if let Some(a) = &existing {
        sig_buffer.set_text(a.signature.as_deref().unwrap_or_default());
        if let Ok(ar) = service.store().autoreply(a.id) {
            ar_enabled.set_active(ar.enabled);
            ar_subject.set_text(&ar.subject);
            ar_until.set_text(&ar.until.map(|d| d.to_string()).unwrap_or_default());
            ar_buffer.set_text(&ar.body);
        }
        name.set_text(&a.display_name);
        email.set_text(&a.email);
        if a.imap.username != a.email {
            username.set_text(&a.imap.username);
        }
        imap.fill(&a.imap);
        smtp.fill(&a.smtp);
        password.set_title("Contraseña nueva (vacía = no cambiar)");
    }

    // Al escribir el email, proponer servidores imap./smtp. del dominio,
    // salvo que el usuario ya los haya cambiado a mano.
    {
        let (ih, sh) = (imap.host.clone(), smtp.host.clone());
        let last = std::cell::RefCell::new(String::new());
        email.connect_changed(move |e| {
            let text = e.text();
            let Some((_, domain)) = text.split_once('@') else { return };
            let mut last = last.borrow_mut();
            for (row, prefix) in [(&ih, "imap"), (&sh, "smtp")] {
                let current = row.text();
                if current.is_empty() || current == format!("{prefix}.{last}") {
                    row.set_text(&format!("{prefix}.{domain}"));
                }
            }
            *last = domain.to_string();
        });
    }

    let error = gtk::Label::builder().wrap(true).css_classes(["error"]).visible(false).build();
    let editing = existing.as_ref().map(|a| a.id);
    let save = gtk::Button::builder()
        .label(if editing.is_some() { "Guardar" } else { "Añadir" })
        .css_classes(["suggested-action"])
        .build();
    let header = adw::HeaderBar::new();
    header.pack_end(&save);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&page);
    content.append(&error);
    page.set_vexpand(true);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&content));

    let dialog = adw::Dialog::builder()
        .title(if editing.is_some() { "Editar cuenta" } else { "Añadir cuenta" })
        .content_width(480)
        .content_height(640)
        .child(&view)
        .build();

    let (w, svc, d) = (window.clone(), service.clone(), dialog.clone());
    save.connect_clicked(move |btn| {
        let email_text = email.text().trim().to_string();
        let user = match username.text().trim() {
            "" => email_text.clone(),
            u => u.to_string(),
        };
        let new = NewAccount {
            auth: Default::default(),
            display_name: name.text().trim().to_string(),
            email: email_text,
            imap: imap.config(&user),
            smtp: smtp.config(&user),
        };
        let pw = password.text().to_string();
        let signature =
            sig_buffer.text(&sig_buffer.start_iter(), &sig_buffer.end_iter(), false).to_string();
        let until = match ar_until.text().trim() {
            "" => None,
            t => match t.parse::<chrono::NaiveDate>() {
                Ok(d) => Some(d),
                Err(_) => {
                    error.set_label("La fecha de la respuesta automática debe ser AAAA-MM-DD.");
                    error.set_visible(true);
                    return;
                }
            },
        };
        let autoreply = rustlook_core::AutoReply {
            enabled: ar_enabled.is_active(),
            subject: ar_subject.text().trim().to_string(),
            body: ar_buffer.text(&ar_buffer.start_iter(), &ar_buffer.end_iter(), false).to_string(),
            until,
        };
        let (w, svc, d, btn, error) =
            (w.clone(), svc.clone(), d.clone(), btn.clone(), error.clone());
        btn.set_sensitive(false);
        gtk::glib::spawn_future_local(async move {
            let s = svc.clone();
            let res = run_bg(async move {
                let account = match editing {
                    Some(id) => s.update_account(id, &new, Some(&pw)).await,
                    None => s.add_account(&new, &pw).await,
                }
                .map_err(|e| e.to_string())?;
                let store = s.store();
                store.set_signature(account.id, Some(&signature)).map_err(|e| e.to_string())?;
                store.set_autoreply(account.id, &autoreply).map_err(|e| e.to_string())
            })
            .await;
            match res {
                Ok(_) => {
                    d.close();
                    show_main(&w, &svc);
                }
                Err(e) => {
                    error.set_label(&e);
                    error.set_visible(true);
                    btn.set_sensitive(true);
                }
            }
        });
    });

    dialog.present(Some(window));
}
