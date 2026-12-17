// SPDX-License-Identifier: GPL-3.0-or-later
//! Ventana de Preferencias: API REST, tokens de acceso y aplicaciones OAuth.
//!
//! Edita `~/.config/rustlook/config.toml`. Los cambios de la API se aplican al
//! reiniciar Rustlook; los tokens valen al momento.

use adw::prelude::*;
use rustlook_core::config::Config;
use rustlook_service::{Service, config};
use std::net::IpAddr;
use std::sync::Arc;

pub fn present(window: &adw::ApplicationWindow, service: &Arc<Service>) {
    let path = match config::default_config_path() {
        Ok(p) => p,
        Err(e) => return error_dialog(window, &e.to_string()),
    };
    let loaded = match config::load(&path) {
        Ok(c) => c,
        Err(e) => return error_dialog(window, &e.to_string()),
    };

    let dialog = adw::PreferencesDialog::builder().title("Preferencias").build();
    let page = adw::PreferencesPage::builder()
        .title("API REST")
        .icon_name("network-server-symbolic")
        .build();
    dialog.add(&page);

    // ---------- API ----------
    let api = adw::PreferencesGroup::builder()
        .title("API REST")
        .description(format!(
            "Otras aplicaciones pueden leer y enviar correo con esta API. \
             Los cambios se aplican al reiniciar Rustlook.\n{}",
            path.display()
        ))
        .build();
    let enabled =
        adw::SwitchRow::builder().title("Activar la API").active(loaded.api.enabled).build();
    let network = adw::SwitchRow::builder()
        .title("Acceso desde la red")
        .subtitle(
            "Si está apagado, solo se accede desde este equipo (127.0.0.1). En red se exige token.",
        )
        .active(loaded.api.network)
        .build();
    let bind = adw::EntryRow::builder()
        .title("Dirección en red")
        .text(loaded.api.bind.to_string())
        .build();
    let port = adw::SpinRow::with_range(1.0, 65535.0, 1.0);
    port.set_title("Puerto");
    port.set_value(loaded.api.port.into());
    api.add(&enabled);
    api.add(&network);
    api.add(&bind);
    api.add(&port);
    page.add(&api);

    let sync_rows = {
        let (enabled, network, bind, port) =
            (enabled.clone(), network.clone(), bind.clone(), port.clone());
        move || {
            let on = enabled.is_active();
            network.set_sensitive(on);
            port.set_sensitive(on);
            bind.set_sensitive(on && network.is_active());
        }
    };
    sync_rows();
    {
        let f = sync_rows.clone();
        enabled.connect_active_notify(move |_| f());
        let f = sync_rows;
        network.connect_active_notify(move |_| f());
    }

    // ---------- Tokens ----------
    let tokens = adw::PreferencesGroup::builder()
        .title("Tokens de acceso")
        .description("Cada aplicación usa su token en la cabecera Authorization: Bearer.")
        .build();
    page.add(&tokens);
    let new_token =
        adw::EntryRow::builder().title("Nombre del token nuevo").show_apply_button(true).build();
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    tokens.add(&list);
    let create_box = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .margin_top(12)
        .build();
    create_box.append(&new_token);
    tokens.add(&create_box);
    refresh_tokens(&list, service);
    {
        let (svc, list, d) = (service.clone(), list.clone(), dialog.clone());
        new_token.connect_apply(move |row| {
            let name = row.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            match svc.create_api_token(&name) {
                Ok(token) => {
                    row.set_text("");
                    refresh_tokens(&list, &svc);
                    show_token(&d, &name, &token);
                }
                Err(e) => d.add_toast(adw::Toast::new(&format!("No se pudo crear: {e}"))),
            }
        });
    }

    // ---------- Cuentas en la nube (OAuth) ----------
    let cloud = adw::PreferencesPage::builder()
        .title("Cuentas en la nube")
        .icon_name("network-workgroup-symbolic")
        .build();
    dialog.add(&cloud);
    let google = adw::PreferencesGroup::builder()
        .title("Google")
        .description(
            "Client ID de una aplicación OAuth de tipo «Aplicación de escritorio» en Google \
             Cloud, con la API de Gmail activada. Vacío: el incluido en esta versión, si lo hay.",
        )
        .build();
    let g_id = adw::EntryRow::builder()
        .title("Client ID")
        .text(loaded.oauth.google.client_id.as_str())
        .build();
    let g_secret = adw::PasswordEntryRow::builder()
        .title("Client secret")
        .text(loaded.oauth.google.client_secret.as_str())
        .build();
    google.add(&g_id);
    google.add(&g_secret);
    cloud.add(&google);
    let microsoft = adw::PreferencesGroup::builder()
        .title("Microsoft")
        .description(
            "Client ID (Application ID) de una app de Microsoft Entra registrada como cliente \
             público, con redirección http://localhost y permisos IMAP.AccessAsUser.All, \
             SMTP.Send, offline_access y MailboxSettings.ReadWrite (Graph).",
        )
        .build();
    let m_id = adw::EntryRow::builder()
        .title("Client ID")
        .text(loaded.oauth.microsoft.client_id.as_str())
        .build();
    microsoft.add(&m_id);
    cloud.add(&microsoft);

    // Guardar al cerrar, solo si algo cambió.
    {
        let (w, svc) = (window.clone(), service.clone());
        dialog.connect_closed(move |_| {
            let mut c: Config = loaded.clone();
            c.api.enabled = enabled.is_active();
            c.api.network = network.is_active();
            c.api.port = port.value() as u16;
            match bind.text().trim().parse::<IpAddr>() {
                Ok(ip) => c.api.bind = ip,
                Err(_) => {
                    return error_dialog(
                        &w,
                        "La dirección en red no es válida; no se ha guardado.",
                    );
                }
            }
            c.oauth.google.client_id = g_id.text().trim().to_string();
            c.oauth.google.client_secret = g_secret.text().trim().to_string();
            c.oauth.microsoft.client_id = m_id.text().trim().to_string();
            if c == loaded {
                return;
            }
            // Los client ID valen al momento; lo de la API, al reiniciar.
            svc.set_oauth_config(&c.oauth);
            if let Err(e) = config::save(&path, &c) {
                error_dialog(&w, &format!("No se pudo guardar la configuración: {e}"));
            }
        });
    }

    dialog.present(Some(window));
}

fn refresh_tokens(list: &gtk::ListBox, service: &Arc<Service>) {
    list.remove_all();
    let tokens = service.store().api_tokens().unwrap_or_default();
    if tokens.is_empty() {
        list.append(
            &adw::ActionRow::builder()
                .title("Sin tokens")
                .subtitle("En modo red la API no responde hasta que crees uno.")
                .build(),
        );
    }
    for t in tokens {
        let used = t.last_used_at.as_deref().map(fmt_date).unwrap_or_else(|| "nunca".into());
        let row = adw::ActionRow::builder()
            .title(t.name.as_str())
            .subtitle(format!("Creado: {} · Último uso: {used}", fmt_date(&t.created_at)))
            .build();
        let revoke = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Revocar")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (svc, list2, id) = (service.clone(), list.clone(), t.id);
        revoke.connect_clicked(move |_| {
            let _ = svc.store().delete_api_token(id);
            refresh_tokens(&list2, &svc);
        });
        row.add_suffix(&revoke);
        list.append(&row);
    }
}

/// Muestra el token una sola vez, con botón de copiar.
fn show_token(parent: &adw::PreferencesDialog, name: &str, token: &str) {
    let label = gtk::Label::builder()
        .label(token)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::Char)
        .css_classes(["monospace", "card"])
        .margin_top(6)
        .build();
    let alert = adw::AlertDialog::builder()
        .heading(format!("Token «{name}» creado"))
        .body("Cópialo ahora: no se volverá a mostrar.")
        .extra_child(&label)
        .build();
    alert.add_responses(&[("copy", "Copiar"), ("close", "Cerrar")]);
    alert.set_response_appearance("copy", adw::ResponseAppearance::Suggested);
    let token = token.to_string();
    alert.connect_response(Some("copy"), move |a, _| a.clipboard().set_text(&token));
    alert.present(Some(parent));
}

fn error_dialog(window: &impl IsA<gtk::Widget>, msg: &str) {
    let alert = adw::AlertDialog::builder().heading("Preferencias").body(msg).build();
    alert.add_response("ok", "Aceptar");
    alert.present(Some(window));
}

/// Fecha RFC 3339 en hora local, o tal cual si no se entiende.
fn fmt_date(s: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string())
        .unwrap_or_else(|_| s.to_string())
}
