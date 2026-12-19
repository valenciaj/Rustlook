// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferencias → Cifrado: claves propias y de contactos, y qué usa cada cuenta.

use crate::run_bg;
use adw::prelude::*;
use gtk::{gio, glib};
use rustlook_core::{AccountCrypto, CryptoKey, CryptoMethod};
use rustlook_service::Service;
use std::rc::Rc;
use std::sync::Arc;

struct Page {
    dialog: adw::PreferencesDialog,
    service: Arc<Service>,
    accounts: adw::PreferencesGroup,
    account_rows: std::cell::RefCell<Vec<gtk::Widget>>,
    mine: gtk::ListBox,
    contacts: gtk::ListBox,
}

fn method_name(m: CryptoMethod) -> &'static str {
    match m {
        CryptoMethod::Pgp => "OpenPGP",
        CryptoMethod::Smime => "S/MIME",
    }
}

fn short(fpr: &str) -> String {
    let tail = &fpr[fpr.len().saturating_sub(16)..];
    tail.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn page(dialog: &adw::PreferencesDialog, service: &Arc<Service>) {
    let page = adw::PreferencesPage::builder()
        .title("Cifrado")
        .icon_name("channel-secure-symbolic")
        .build();
    dialog.add(&page);

    let accounts = adw::PreferencesGroup::builder()
        .title("Cuentas")
        .description("Clave de cada cuenta y qué hacer por defecto al escribir")
        .build();
    page.add(&accounts);

    let own = adw::PreferencesGroup::builder()
        .title("Mis claves")
        .description("La parte secreta se guarda en el llavero de GNOME")
        .build();
    page.add(&own);
    let mine = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    own.add(&mine);

    // Crear clave para una cuenta.
    let create = adw::PreferencesGroup::builder().title("Crear").build();
    page.add(&create);
    let emails: Vec<String> =
        service.store().accounts().unwrap_or_default().into_iter().map(|a| a.email).collect();
    let refs: Vec<&str> = emails.iter().map(String::as_str).collect();
    let for_account =
        adw::ComboRow::builder().title("Para").model(&gtk::StringList::new(&refs)).build();
    create.add(&for_account);
    let buttons = gtk::Box::builder().spacing(6).margin_top(6).build();
    let new_pgp = gtk::Button::with_label("Crear clave OpenPGP");
    let new_smime = gtk::Button::builder()
        .label("Crear certificado S/MIME")
        .tooltip_text("Autofirmado: sirve con quien lo acepte a mano. Para el resto, importa uno de una autoridad.")
        .build();
    buttons.append(&new_pgp);
    buttons.append(&new_smime);
    create.add(&buttons);
    let importing = adw::PreferencesGroup::builder().title("Importar").build();
    page.add(&importing);
    let password = adw::PasswordEntryRow::builder()
        .title("Contraseña o frase de paso del archivo (si la tiene)")
        .build();
    importing.add(&password);
    let import = gtk::Button::builder()
        .label("Importar clave o certificado…")
        .tooltip_text("OpenPGP (.asc), certificado (.pem, .crt) o PKCS#12 (.p12, .pfx)")
        .margin_top(6)
        .halign(gtk::Align::Start)
        .build();
    importing.add(&import);

    let others = adw::PreferencesGroup::builder()
        .title("Claves de contactos")
        .description("Para cifrarles. Los certificados S/MIME se guardan solos al recibir un correo firmado.")
        .build();
    page.add(&others);
    let contacts = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    others.add(&contacts);

    let p = Rc::new(Page {
        dialog: dialog.clone(),
        service: service.clone(),
        accounts,
        account_rows: Default::default(),
        mine,
        contacts,
    });
    p.refresh();

    for (button, method) in [(new_pgp, CryptoMethod::Pgp), (new_smime, CryptoMethod::Smime)] {
        let (p, combo, emails) = (p.clone(), for_account.clone(), emails.clone());
        button.connect_clicked(move |b| {
            let Some(email) = emails.get(combo.selected() as usize).cloned() else {
                p.dialog.add_toast(adw::Toast::new("Primero añade una cuenta de correo"));
                return;
            };
            let name = p
                .service
                .store()
                .accounts()
                .unwrap_or_default()
                .into_iter()
                .find(|a| a.email == email)
                .map(|a| a.display_name)
                .unwrap_or_default();
            b.set_sensitive(false);
            let (p, b) = (p.clone(), b.clone());
            glib::spawn_future_local(async move {
                let svc = p.service.clone();
                let (n, e) = (name.clone(), email.clone());
                let r = run_bg(async move {
                    match method {
                        CryptoMethod::Pgp => svc.generate_pgp_key(&n, &e).await,
                        CryptoMethod::Smime => svc.generate_smime_cert(&n, &e).await,
                    }
                })
                .await;
                b.set_sensitive(true);
                match r {
                    Ok(k) => {
                        // Si la cuenta no tenía clave de este tipo, se le asigna.
                        p.assign_if_empty(&email, &k);
                        p.dialog.add_toast(adw::Toast::new(&format!(
                            "Creada: {} {}",
                            method_name(method),
                            short(&k.fingerprint)
                        )));
                    }
                    Err(e) => {
                        p.dialog.add_toast(adw::Toast::new(&format!("No se pudo crear: {e}")))
                    }
                }
                p.refresh();
            });
        });
    }

    {
        let (p, password) = (p.clone(), password.clone());
        import.connect_clicked(move |b| {
            let dialog = gtk::FileDialog::builder().title("Importar clave o certificado").build();
            let root = b.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            let (p, password) = (p.clone(), password.clone());
            dialog.open(root.as_ref(), gio::Cancellable::NONE, move |res| {
                let Some(path) = res.ok().and_then(|f| f.path()) else { return };
                let data = match std::fs::read(&path) {
                    Ok(d) => d,
                    Err(e) => {
                        p.dialog.add_toast(adw::Toast::new(&format!("No se pudo leer: {e}")));
                        return;
                    }
                };
                let pw = password.text().to_string();
                let p = p.clone();
                let password = password.clone();
                glib::spawn_future_local(async move {
                    let svc = p.service.clone();
                    let r = run_bg(async move { svc.import_crypto_key(&data, &pw).await }).await;
                    match r {
                        Ok(k) => {
                            password.set_text("");
                            for e in &k.emails {
                                if k.has_secret {
                                    p.assign_if_empty(e, &k);
                                }
                            }
                            p.dialog.add_toast(adw::Toast::new(&format!("Importada: {}", k.label)));
                        }
                        Err(e) => p
                            .dialog
                            .add_toast(adw::Toast::new(&format!("No se pudo importar: {e}"))),
                    }
                    p.refresh();
                });
            });
        });
    }
}

impl Page {
    fn assign_if_empty(&self, email: &str, k: &CryptoKey) {
        let store = self.service.store();
        let Some(acc) = store
            .accounts()
            .unwrap_or_default()
            .into_iter()
            .find(|a| a.email.eq_ignore_ascii_case(email))
        else {
            return;
        };
        let mut c = store.account_crypto(acc.id).unwrap_or_default();
        let slot = match k.method {
            CryptoMethod::Pgp => &mut c.pgp_key_id,
            CryptoMethod::Smime => &mut c.smime_key_id,
        };
        if slot.is_none() {
            *slot = Some(k.id);
            // Si la otra no está, el sistema de la cuenta pasa a ser este.
            let other = match k.method {
                CryptoMethod::Pgp => c.smime_key_id,
                CryptoMethod::Smime => c.pgp_key_id,
            };
            if other.is_none() {
                c.method = k.method;
            }
            if let Err(e) = store.set_account_crypto(&c) {
                tracing::warn!(error = %e, "no se pudo asignar la clave a la cuenta");
            }
        }
    }

    fn refresh(self: &Rc<Self>) {
        let keys = self.service.store().crypto_keys().unwrap_or_default();
        for list in [&self.mine, &self.contacts] {
            list.remove_all();
        }
        let (own, others): (Vec<_>, Vec<_>) = keys.iter().cloned().partition(|k| k.has_secret);
        for (list, keys, empty) in [
            (&self.mine, own.clone(), "Aún no tienes claves"),
            (&self.contacts, others, "Ninguna todavía"),
        ] {
            if keys.is_empty() {
                list.append(&adw::ActionRow::builder().title(empty).build());
            }
            for k in keys {
                list.append(&self.key_row(&k));
            }
        }
        self.refresh_accounts(&own);
    }

    fn key_row(self: &Rc<Self>, k: &CryptoKey) -> adw::ActionRow {
        let mut subtitle = format!("{} · {}", method_name(k.method), short(&k.fingerprint));
        if !k.emails.is_empty() {
            subtitle = format!("{} · {subtitle}", k.emails.join(", "));
        }
        if let Some(exp) = &k.expires_at {
            subtitle.push_str(&format!(" · caduca {}", &exp[..10.min(exp.len())]));
        }
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&k.label).as_str())
            .subtitle(glib::markup_escape_text(&subtitle).as_str())
            .tooltip_text(format!("Huella: {}", k.fingerprint))
            .build();
        let export = gtk::Button::builder()
            .icon_name("document-save-symbolic")
            .tooltip_text("Guardar la parte pública (para dársela a otros)")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let name = match k.method {
            CryptoMethod::Pgp => {
                format!("{}.asc", k.emails.first().cloned().unwrap_or("clave".into()))
            }
            CryptoMethod::Smime => {
                format!("{}.pem", k.emails.first().cloned().unwrap_or("certificado".into()))
            }
        };
        let public = k.public.clone();
        export.connect_clicked(move |b| {
            let dialog = gtk::FileDialog::builder()
                .title("Guardar clave pública")
                .initial_name(&name)
                .build();
            let root = b.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            let public = public.clone();
            dialog.save(root.as_ref(), gio::Cancellable::NONE, move |res| {
                let Some(path) = res.ok().and_then(|f| f.path()) else { return };
                if let Err(e) = std::fs::write(&path, &public) {
                    tracing::error!(error = %e, "no se pudo guardar la clave pública");
                }
            });
        });
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Quitar")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (p, id, own, label) = (self.clone(), k.id, k.has_secret, k.label.clone());
        remove.connect_clicked(move |_| {
            let body = if own {
                format!("Se borrará la parte secreta de «{label}» del llavero. Sin ella no podrás leer los correos que te cifraron con esta clave. Guarda antes una copia si la necesitas.")
            } else {
                format!("Ya no podrás cifrar a «{label}» hasta volver a importar su clave.")
            };
            let alert = adw::AlertDialog::new(Some("¿Quitar la clave?"), Some(&body));
            alert.add_responses(&[("cancel", "Cancelar"), ("remove", "Quitar")]);
            alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
            let parent = p.dialog.clone();
            let p = p.clone();
            alert.connect_response(None, move |_, r| {
                if r != "remove" {
                    return;
                }
                let p = p.clone();
                glib::spawn_future_local(async move {
                    let svc = p.service.clone();
                    if let Err(e) = run_bg(async move { svc.delete_crypto_key(id).await }).await {
                        p.dialog.add_toast(adw::Toast::new(&format!("No se pudo quitar: {e}")));
                    }
                    p.refresh();
                });
            });
            alert.present(Some(&parent));
        });
        row.add_suffix(&export);
        row.add_suffix(&remove);
        row
    }

    fn refresh_accounts(self: &Rc<Self>, own: &[CryptoKey]) {
        for w in self.account_rows.borrow_mut().drain(..) {
            self.accounts.remove(&w);
        }
        let accounts = self.service.store().accounts().unwrap_or_default();
        if accounts.is_empty() {
            let r = adw::ActionRow::builder().title("Sin cuentas de correo").build();
            self.accounts.add(&r);
            self.account_rows.borrow_mut().push(r.upcast());
        }
        for a in accounts {
            let c = self
                .service
                .store()
                .account_crypto(a.id)
                .unwrap_or(AccountCrypto { account_id: a.id, ..Default::default() });
            let exp = adw::ExpanderRow::builder()
                .title(a.email.as_str())
                .subtitle(match (c.pgp_key_id, c.smime_key_id) {
                    (None, None) => "Sin clave".to_string(),
                    _ => format!(
                        "{}{}{}",
                        method_name(c.method),
                        if c.sign_by_default { " · firmar siempre" } else { "" },
                        if c.encrypt_by_default { " · cifrar siempre" } else { "" }
                    ),
                })
                .build();
            let method = adw::ComboRow::builder()
                .title("Sistema")
                .model(&gtk::StringList::new(&["OpenPGP", "S/MIME"]))
                .selected(if c.method == CryptoMethod::Smime { 1 } else { 0 })
                .build();
            let pick = |m: CryptoMethod, current: Option<i64>| {
                let keys: Vec<&CryptoKey> = own.iter().filter(|k| k.method == m).collect();
                let mut names = vec!["Ninguna".to_string()];
                names.extend(
                    keys.iter().map(|k| format!("{} ({})", k.label, short(&k.fingerprint))),
                );
                let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                let pos = current
                    .and_then(|id| keys.iter().position(|k| k.id == id))
                    .map(|p| p + 1)
                    .unwrap_or(0);
                let row = adw::ComboRow::builder()
                    .title(format!("Clave {}", method_name(m)))
                    .model(&gtk::StringList::new(&refs))
                    .selected(pos as u32)
                    .build();
                let ids: Vec<i64> = keys.iter().map(|k| k.id).collect();
                (row, ids)
            };
            let (pgp, pgp_ids) = pick(CryptoMethod::Pgp, c.pgp_key_id);
            let (smime, smime_ids) = pick(CryptoMethod::Smime, c.smime_key_id);
            let sign =
                adw::SwitchRow::builder().title("Firmar siempre").active(c.sign_by_default).build();
            let encrypt = adw::SwitchRow::builder()
                .title("Cifrar siempre")
                .subtitle("Solo se puede enviar si hay clave de todos los destinatarios")
                .active(c.encrypt_by_default)
                .build();
            for w in [
                method.upcast_ref::<gtk::Widget>(),
                pgp.upcast_ref(),
                smime.upcast_ref(),
                sign.upcast_ref(),
                encrypt.upcast_ref(),
            ] {
                exp.add_row(w);
            }
            let save = {
                let (svc, d) = (self.service.clone(), self.dialog.clone());
                let (method, pgp, smime, sign, encrypt) =
                    (method.clone(), pgp.clone(), smime.clone(), sign.clone(), encrypt.clone());
                let account_id = a.id;
                Rc::new(move || {
                    let pick = |row: &adw::ComboRow, ids: &[i64]| {
                        (row.selected() as usize).checked_sub(1).and_then(|i| ids.get(i).copied())
                    };
                    let c = AccountCrypto {
                        account_id,
                        method: if method.selected() == 1 {
                            CryptoMethod::Smime
                        } else {
                            CryptoMethod::Pgp
                        },
                        pgp_key_id: pick(&pgp, &pgp_ids),
                        smime_key_id: pick(&smime, &smime_ids),
                        sign_by_default: sign.is_active(),
                        encrypt_by_default: encrypt.is_active(),
                    };
                    if let Err(e) = svc.store().set_account_crypto(&c) {
                        d.add_toast(adw::Toast::new(&format!("No se pudo guardar: {e}")));
                    }
                })
            };
            for row in [&method, &pgp, &smime] {
                let save = save.clone();
                row.connect_selected_notify(move |_| save());
            }
            for row in [&sign, &encrypt] {
                let save = save.clone();
                row.connect_active_notify(move |_| save());
            }
            self.accounts.add(&exp);
            self.account_rows.borrow_mut().push(exp.upcast());
        }
    }
}
