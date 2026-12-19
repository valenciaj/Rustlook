// SPDX-License-Identifier: GPL-3.0-or-later
//! Ventana de Preferencias: ajustes generales, API REST, tokens de acceso, aplicaciones
//! OAuth y cuentas CalDAV/CardDAV.
//!
//! Edita `~/.config/rustlook/config.toml`. Los cambios de la API se aplican al
//! reiniciar Rustlook; los tokens valen al momento.

use adw::prelude::*;
use rustlook_core::config::{Config, Layout};
use rustlook_core::{AuthMethod, OAuthProvider};
use rustlook_service::{Service, config};
use std::net::IpAddr;
use std::sync::Arc;

pub fn present(window: &adw::ApplicationWindow, service: &Arc<Service>) {
    present_at(window, service, None);
}

/// Abre Preferencias en la página `page` (su nombre), si se da.
pub fn present_at(window: &adw::ApplicationWindow, service: &Arc<Service>, open: Option<&str>) {
    let path = match config::default_config_path() {
        Ok(p) => p,
        Err(e) => return error_dialog(window, &e.to_string()),
    };
    let loaded = match config::load(&path) {
        Ok(c) => c,
        Err(e) => return error_dialog(window, &e.to_string()),
    };

    let dialog = adw::PreferencesDialog::builder().title("Preferencias").build();
    let general = General::build(&dialog, &loaded, service);
    let appearance = crate::appearance::page(&dialog, &loaded);
    let task_prefs = crate::task_prefs::TaskPrefs::build(&dialog, &loaded);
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

    dav_page(&dialog, service);
    crate::crypto_prefs::page(&dialog, service);
    let labels = crate::labels::page(&dialog, service, &loaded);
    let feeds = crate::feeds_prefs::page(&dialog, &loaded);
    let import = crate::importer::page(&dialog, service, &loaded);
    if let Some(name) = open {
        dialog.set_visible_page_name(name);
    }
    let sending = crate::send_later::page(&dialog, service, &loaded);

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
            general.apply(&mut c);
            labels.apply(&mut c);
            import.apply(&mut c);
            appearance.apply(&mut c);
            task_prefs.apply(&mut c);
            feeds.apply(&mut c);
            sending.apply(&mut c);
            if c == loaded {
                return;
            }
            // Todo vale al momento salvo la API, que se aplica al reiniciar.
            svc.set_settings(&c);
            // Lista y barra lateral (etiquetas, carpetas virtuales) con los ajustes nuevos.
            crate::labels::refresh_mail();
            crate::mail_view::refresh_layout();
            if let Err(e) = config::save(&path, &c) {
                error_dialog(&w, &format!("No se pudo guardar la configuración: {e}"));
            }
        });
    }

    dialog.present(Some(window));
}

/// Cuentas CalDAV/CardDAV: lista (sincronizar, quitar) y alta.
fn dav_page(dialog: &adw::PreferencesDialog, service: &Arc<Service>) {
    let page = adw::PreferencesPage::builder()
        .title("Calendarios y contactos")
        .icon_name("x-office-calendar-symbolic")
        .build();
    dialog.add(&page);
    let accounts = adw::PreferencesGroup::builder()
        .title("Cuentas CalDAV/CardDAV")
        .description(
            "Nextcloud, Radicale, Fastmail, iCloud (con contraseña de aplicación)… \
             Se sincronizan en los dos sentidos (el intervalo está en General).",
        )
        .build();
    page.add(&accounts);
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    accounts.add(&list);
    let google = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .margin_top(12)
        .build();
    accounts.add(&google);
    let list = DavLists { accounts: list, google };
    refresh_dav(&list, service, dialog);

    let add = adw::PreferencesGroup::builder().title("Añadir cuenta").build();
    page.add(&add);
    let name = adw::EntryRow::builder().title("Nombre (opcional)").build();
    let url = adw::EntryRow::builder().title("Dirección del servidor").build();
    url.set_input_purpose(gtk::InputPurpose::Url);
    let user = adw::EntryRow::builder().title("Usuario").build();
    let password = adw::PasswordEntryRow::builder().title("Contraseña").build();
    for r in [&name, &url, &user] {
        add.add(r);
    }
    add.add(&password);
    let button = gtk::Button::builder()
        .label("Añadir y sincronizar")
        .css_classes(["suggested-action", "pill"])
        .halign(gtk::Align::Center)
        .margin_top(12)
        .build();
    add.add(&button);
    let (svc, d, list2) = (service.clone(), dialog.clone(), list.clone());
    button.connect_clicked(move |b| {
        let (n, u, us, pw) = (
            name.text().trim().to_string(),
            url.text().trim().to_string(),
            user.text().trim().to_string(),
            password.text().to_string(),
        );
        if u.is_empty() || us.is_empty() {
            d.add_toast(adw::Toast::new("Escribe la dirección y el usuario"));
            return;
        }
        b.set_sensitive(false);
        b.set_label("Conectando…");
        let (svc, d, list, b) = (svc.clone(), d.clone(), list2.clone(), b.clone());
        let fields = (name.clone(), url.clone(), user.clone(), password.clone());
        gtk::glib::spawn_future_local(async move {
            let s2 = svc.clone();
            let r = crate::run_bg(async move { s2.add_dav_account(&n, &u, &us, &pw).await }).await;
            b.set_sensitive(true);
            b.set_label("Añadir y sincronizar");
            match r {
                Ok((acc, rep)) => {
                    fields.0.set_text("");
                    fields.1.set_text("");
                    fields.2.set_text("");
                    fields.3.set_text("");
                    refresh_dav(&list, &svc, &d);
                    d.add_toast(adw::Toast::new(&format!(
                        "«{}» añadida: {} eventos y contactos",
                        acc.name, rep.downloaded
                    )));
                }
                Err(e) => d.add_toast(adw::Toast::new(&format!("No se pudo añadir: {e}"))),
            }
        });
    });
}

/// Listas de la página: cuentas DAV y cuentas de Google o Microsoft sin enlazar.
#[derive(Clone)]
struct DavLists {
    accounts: gtk::ListBox,
    google: gtk::ListBox,
}

/// Cuentas de correo de Google o Microsoft cuyo calendario aún no está enlazado.
fn refresh_google(lists: &DavLists, service: &Arc<Service>, dialog: &adw::PreferencesDialog) {
    let list = &lists.google;
    list.remove_all();
    let linked: Vec<i64> = service
        .dav_accounts()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|a| a.mail_account_id)
        .collect();
    let google: Vec<_> = service
        .store()
        .accounts()
        .unwrap_or_default()
        .into_iter()
        .filter(|a| matches!(a.auth, AuthMethod::OAuth { .. }))
        .filter(|a| !linked.contains(&a.id))
        .collect();
    list.set_visible(!google.is_empty());
    for a in google {
        let what = match a.auth {
            AuthMethod::OAuth { provider: OAuthProvider::Microsoft } => {
                "Calendario y Contactos de Microsoft 365, con la misma sesión que el correo"
            }
            _ => "Google Calendar y Contactos, con la misma sesión que el correo",
        };
        let row = adw::ActionRow::builder().title(a.email.as_str()).subtitle(what).build();
        let link = gtk::Button::builder()
            .label("Enlazar")
            .valign(gtk::Align::Center)
            .css_classes(["suggested-action"])
            .build();
        let (svc, lists, d, id) = (service.clone(), lists.clone(), dialog.clone(), a.id);
        link.connect_clicked(move |b| {
            b.set_sensitive(false);
            b.set_label("Enlazando…");
            let (svc, lists, d, b) = (svc.clone(), lists.clone(), d.clone(), b.clone());
            gtk::glib::spawn_future_local(async move {
                let s2 = svc.clone();
                let r = crate::run_bg(async move { s2.link_cloud(id).await }).await;
                b.set_sensitive(true);
                b.set_label("Enlazar");
                let msg = match r {
                    Ok((_, rep)) => format!("Enlazada: {} eventos y contactos", rep.downloaded),
                    Err(e) => format!("No se pudo enlazar: {e}"),
                };
                refresh_dav(&lists, &svc, &d);
                d.add_toast(adw::Toast::new(&msg));
            });
        });
        row.add_suffix(&link);
        list.append(&row);
    }
}

fn refresh_dav(lists: &DavLists, service: &Arc<Service>, dialog: &adw::PreferencesDialog) {
    refresh_google(lists, service, dialog);
    let list = &lists.accounts;
    list.remove_all();
    let accounts = service.dav_accounts().unwrap_or_default();
    if accounts.is_empty() {
        list.append(
            &adw::ActionRow::builder()
                .title("Sin cuentas")
                .subtitle("Calendarios y contactos se guardan solo en este equipo.")
                .build(),
        );
    }
    for a in accounts {
        let last = a.last_sync.as_deref().map(fmt_date).unwrap_or_else(|| "nunca".into());
        let row = adw::ActionRow::builder()
            .title(a.name.as_str())
            .subtitle(format!("{} · Última sincronización: {last}", a.username))
            .build();
        let sync = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text("Sincronizar ahora")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Quitar (no borra nada en el servidor)")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        {
            let (svc, list, d, id) = (service.clone(), lists.clone(), dialog.clone(), a.id);
            sync.connect_clicked(move |b| {
                b.set_sensitive(false);
                let (svc, list, d, b) = (svc.clone(), list.clone(), d.clone(), b.clone());
                gtk::glib::spawn_future_local(async move {
                    let s2 = svc.clone();
                    let r = crate::run_bg(async move { s2.sync_dav(id).await }).await;
                    b.set_sensitive(true);
                    let msg = match r {
                        Ok(r) => format!(
                            "Sincronizada: {} bajados, {} subidos, {} borrados",
                            r.downloaded, r.uploaded, r.deleted
                        ),
                        Err(e) => format!("Error: {e}"),
                    };
                    refresh_dav(&list, &svc, &d);
                    d.add_toast(adw::Toast::new(&msg));
                });
            });
        }
        {
            let (svc, list, d, id) = (service.clone(), lists.clone(), dialog.clone(), a.id);
            let name = a.name.clone();
            remove.connect_clicked(move |_| {
                let alert = adw::AlertDialog::builder()
                    .heading(format!("¿Quitar «{name}»?"))
                    .body("Se borran de este equipo sus calendarios y contactos. En el servidor no se toca nada.")
                    .build();
                alert.add_responses(&[("cancel", "Cancelar"), ("remove", "Quitar")]);
                alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
                let (svc, list, d2) = (svc.clone(), list.clone(), d.clone());
                alert.connect_response(Some("remove"), move |_, _| {
                    let (svc, list, d2) = (svc.clone(), list.clone(), d2.clone());
                    gtk::glib::spawn_future_local(async move {
                        let s2 = svc.clone();
                        if let Err(e) = crate::run_bg(async move { s2.remove_dav_account(id).await }).await {
                            d2.add_toast(adw::Toast::new(&format!("No se pudo quitar: {e}")));
                        }
                        refresh_dav(&list, &svc, &d2);
                    });
                });
                alert.present(Some(&d));
            });
        }
        row.add_suffix(&sync);
        row.add_suffix(&remove);
        list.append(&row);
    }
}

/// Página «General»: correo, lectura, redacción, avisos, calendario y respuesta
/// automática. Todo se aplica al cerrar Preferencias, sin reiniciar.
struct General {
    mail_sync: adw::SpinRow,
    idle: adw::SwitchRow,
    page_size: adw::SpinRow,
    mark_read: adw::SwitchRow,
    prefer_html: adw::SwitchRow,
    remote_images: adw::SwitchRow,
    autosave: adw::SpinRow,
    suggestions: adw::SpinRow,
    notify: adw::SwitchRow,
    notify_inactive: adw::SwitchRow,
    cal_sync: adw::SpinRow,
    agenda_days: adw::SpinRow,
    repeat_days: adw::SpinRow,
    threads: crate::thread_prefs::ThreadPrefs,
    spam_enabled: adw::SwitchRow,
    spam_threshold: adw::SpinRow,
    spam_min: adw::SpinRow,
    spam_server: adw::SwitchRow,
    spam_read: adw::SwitchRow,
    archive: crate::archive_prefs::ArchivePrefs,
    layout: adw::ComboRow,
}

fn spin(title: &str, subtitle: &str, min: f64, max: f64, step: f64, value: u32) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(min, max, step);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_value(f64::from(value));
    row
}

fn switch(title: &str, subtitle: &str, active: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build()
}

impl General {
    fn build(dialog: &adw::PreferencesDialog, c: &Config, service: &Arc<Service>) -> Self {
        let page = adw::PreferencesPage::builder()
            .title("General")
            .icon_name("preferences-system-symbolic")
            .build();
        dialog.add(&page);
        let g = Self {
            mail_sync: spin(
                "Sincronizar cada (minutos)",
                "0: solo con el botón",
                0.0,
                1440.0,
                1.0,
                c.mail.sync_minutes,
            ),
            idle: switch(
                "Correo nuevo al instante",
                "Mantiene abierta la bandeja de entrada (IMAP IDLE). Se aplica al reiniciar.",
                c.mail.idle,
            ),
            page_size: spin(
                "Mensajes por lista",
                "En cada carpeta y en las búsquedas",
                50.0,
                5000.0,
                50.0,
                c.mail.page_size,
            ),
            mark_read: switch("Marcar como leído al abrir", "", c.reading.mark_read_on_open),
            prefer_html: switch(
                "Mostrar la versión HTML",
                "Si no, se muestra el texto cuando lo hay",
                c.reading.prefer_html,
            ),
            remote_images: switch(
                "Cargar imágenes remotas",
                "El remitente puede saber que has abierto el correo",
                c.reading.remote_images,
            ),
            autosave: spin(
                "Guardar borrador cada (segundos)",
                "0: solo al cerrar",
                0.0,
                600.0,
                5.0,
                c.compose.autosave_seconds,
            ),
            suggestions: spin(
                "Contactos sugeridos",
                "Al escribir destinatarios",
                1.0,
                20.0,
                1.0,
                c.compose.suggestions,
            ),
            notify: switch("Avisar del correo nuevo", "", c.notifications.enabled),
            notify_inactive: switch(
                "Solo con la ventana en segundo plano",
                "",
                c.notifications.only_when_inactive,
            ),
            cal_sync: spin(
                "Sincronizar cada (minutos)",
                "Cuentas CalDAV/CardDAV, Google y Microsoft. 0: solo con el botón",
                0.0,
                1440.0,
                1.0,
                c.calendar.sync_minutes,
            ),
            agenda_days: spin(
                "Días en la agenda",
                "A partir del día elegido",
                1.0,
                60.0,
                1.0,
                c.calendar.agenda_days,
            ),
            repeat_days: spin(
                "No repetir al mismo remitente durante (días)",
                "Respuesta automática en cuentas IMAP",
                1.0,
                60.0,
                1.0,
                c.autoreply.repeat_days,
            ),
            threads: crate::thread_prefs::ThreadPrefs::new(c),
            spam_enabled: switch(
                "Apartar el correo no deseado",
                "Mira el correo nuevo de la bandeja de entrada y lo mueve a Correo no deseado",
                c.spam.enabled,
            ),
            spam_threshold: spin(
                "Exigencia (%)",
                "Puntuación a partir de la que es spam. Más alto: menos falsos positivos",
                50.0,
                99.0,
                1.0,
                c.spam.threshold,
            ),
            spam_min: spin(
                "Aprender antes de decidir",
                "Mensajes de cada tipo (spam y bueno) que hay que marcar primero",
                1.0,
                1000.0,
                1.0,
                c.spam.min_trained,
            ),
            spam_server: switch(
                "Hacer caso al servidor",
                "Si el servidor ya lo marca como spam (X-Spam-Flag)",
                c.spam.trust_server,
            ),
            spam_read: switch("Marcarlo como leído", "", c.spam.mark_read),
            archive: crate::archive_prefs::ArchivePrefs::new(&c.archive, service),
            layout: {
                let names: Vec<&str> = Layout::ALL.iter().map(|l| l.label()).collect();
                let row = adw::ComboRow::builder()
                    .title("Distribución de los paneles")
                    .subtitle("Clásica: lista arriba y mensaje debajo. Ancha: mensaje a todo lo ancho, debajo de carpetas y lista. Vertical: tres columnas.")
                    .model(&gtk::StringList::new(&names))
                    .build();
                let pos = Layout::ALL.iter().position(|l| *l == c.view.layout).unwrap_or(0);
                row.set_selected(pos as u32);
                row
            },
        };
        let group = |title: &str, rows: &[&gtk::Widget]| {
            let gr = adw::PreferencesGroup::builder().title(title).build();
            for r in rows {
                gr.add(*r);
            }
            page.add(&gr);
        };
        group("Vista", &[g.layout.upcast_ref()]);
        group("Correo", &[g.mail_sync.upcast_ref(), g.idle.upcast_ref(), g.page_size.upcast_ref()]);
        group(
            "Lectura",
            &[g.mark_read.upcast_ref(), g.prefer_html.upcast_ref(), g.remote_images.upcast_ref()],
        );
        page.add(&g.threads.group);
        group("Redacción", &[g.autosave.upcast_ref(), g.suggestions.upcast_ref()]);
        group("Avisos", &[g.notify.upcast_ref(), g.notify_inactive.upcast_ref()]);
        group("Calendario y contactos", &[g.cal_sync.upcast_ref(), g.agenda_days.upcast_ref()]);
        group("Respuesta automática", &[g.repeat_days.upcast_ref()]);
        {
            let gr = adw::PreferencesGroup::builder()
                .title("Correo no deseado")
                .description("Aprende de «Es spam» (J) y «No es spam» (Mayús+J), y de lo que muevas a o desde Correo no deseado. Lo que llega de tus contactos nunca se aparta.")
                .build();
            for r in [
                g.spam_enabled.upcast_ref::<gtk::Widget>(),
                g.spam_threshold.upcast_ref(),
                g.spam_min.upcast_ref(),
                g.spam_server.upcast_ref(),
                g.spam_read.upcast_ref(),
            ] {
                gr.add(r);
            }
            let learned = |svc: &Service| match svc.spam_stats() {
                Ok(t) => format!("Aprendidos: {} spam y {} buenos", t.spam, t.ham),
                Err(_) => String::new(),
            };
            let stats = adw::ActionRow::builder().title(learned(service)).build();
            let reset = gtk::Button::builder()
                .label("Olvidar lo aprendido")
                .valign(gtk::Align::Center)
                .css_classes(["destructive-action"])
                .build();
            let (svc, row, d) = (service.clone(), stats.clone(), dialog.clone());
            reset.connect_clicked(move |_| {
                let alert = adw::AlertDialog::new(
                    Some("¿Olvidar lo aprendido?"),
                    Some("El filtro empezará de cero y no apartará nada hasta que vuelvas a marcar mensajes."),
                );
                alert.add_responses(&[("cancel", "Cancelar"), ("reset", "Olvidar")]);
                alert.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
                let (svc, row) = (svc.clone(), row.clone());
                alert.connect_response(None, move |_, r| {
                    if r == "reset" && svc.spam_reset().is_ok() {
                        row.set_title(&learned(&svc));
                    }
                });
                alert.present(Some(&d));
            });
            stats.add_suffix(&reset);
            gr.add(&stats);
            page.add(&gr);
            let deps = [
                g.spam_threshold.clone().upcast::<gtk::Widget>(),
                g.spam_min.clone().upcast(),
                g.spam_server.clone().upcast(),
                g.spam_read.clone().upcast(),
            ];
            for d in &deps {
                d.set_sensitive(c.spam.enabled);
            }
            g.spam_enabled.connect_active_notify(move |s| {
                for d in &deps {
                    d.set_sensitive(s.is_active());
                }
            });
        }
        g.archive.attach(&page, service);
        {
            let dep = g.notify_inactive.clone();
            g.notify.connect_active_notify(move |s| dep.set_sensitive(s.is_active()));
            g.notify_inactive.set_sensitive(c.notifications.enabled);
        }
        g
    }

    fn apply(&self, c: &mut Config) {
        let n = |s: &adw::SpinRow| s.value() as u32;
        c.mail.sync_minutes = n(&self.mail_sync);
        c.mail.idle = self.idle.is_active();
        c.mail.page_size = n(&self.page_size);
        c.reading.mark_read_on_open = self.mark_read.is_active();
        c.reading.prefer_html = self.prefer_html.is_active();
        c.reading.remote_images = self.remote_images.is_active();
        c.compose.autosave_seconds = n(&self.autosave);
        c.compose.suggestions = n(&self.suggestions);
        c.notifications.enabled = self.notify.is_active();
        c.notifications.only_when_inactive = self.notify_inactive.is_active();
        c.calendar.sync_minutes = n(&self.cal_sync);
        c.calendar.agenda_days = n(&self.agenda_days);
        c.autoreply.repeat_days = n(&self.repeat_days);
        self.threads.apply(c);
        c.spam.enabled = self.spam_enabled.is_active();
        c.spam.threshold = n(&self.spam_threshold);
        c.spam.min_trained = n(&self.spam_min);
        c.spam.trust_server = self.spam_server.is_active();
        c.spam.mark_read = self.spam_read.is_active();
        self.archive.apply(c);
        if let Some(l) = Layout::ALL.get(self.layout.selected() as usize) {
            c.view.layout = *l;
        }
    }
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
