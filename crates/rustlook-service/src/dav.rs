// SPDX-License-Identifier: GPL-3.0-or-later
//! Sincronización CalDAV/CardDAV en los dos sentidos.
//!
//! Por cada colección: 1) borra en el servidor lo borrado aquí, 2) sube lo cambiado
//! aquí (`dirty`), 3) baja lo cambiado allí. Si los dos lados cambiaron lo mismo, gana
//! el servidor (la subida falla con 412 y en el paso 3 se baja su versión).

use crate::{Result, Service};
use rustlook_core::{AuthMethod, Credential, DavAccount, NewContact, NewEvent, OAuthProvider};
use rustlook_dav::{Auth, Client, Kind, ical, vcard};
use rustlook_secrets::SecretKind;
use rustlook_store::{DavCollection, SyncItem};
use serde::Serialize;
use std::collections::HashMap;

/// Resultado de una sincronización.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DavSyncReport {
    /// Eventos y contactos bajados o actualizados desde el servidor.
    pub downloaded: usize,
    /// Subidos al servidor.
    pub uploaded: usize,
    /// Borrados (aquí o allí).
    pub deleted: usize,
}

fn store_kind(k: Kind) -> DavCollection {
    match k {
        Kind::Calendar => DavCollection::Calendar,
        Kind::AddressBook => DavCollection::AddressBook,
    }
}

/// Nombre de archivo seguro a partir del UID.
fn file_name(uid: &str, kind: Kind) -> String {
    let safe: String = uid
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '-' })
        .collect();
    format!("{safe}.{}", if kind == Kind::Calendar { "ics" } else { "vcf" })
}

/// URL con los `%XX` decodificados, para comparar lo que guardamos con lo que lista
/// el servidor (uno puede escribir `@` y el otro `%40`).
fn same_url(u: &str) -> String {
    let b = u.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Service {
    pub fn dav_accounts(&self) -> Result<Vec<DavAccount>> {
        Ok(self.store().dav_accounts()?)
    }

    /// Comprueba el servidor, da de alta la cuenta, guarda la contraseña y sincroniza.
    pub async fn add_dav_account(
        &self,
        name: &str,
        url: &str,
        username: &str,
        password: &str,
    ) -> Result<(DavAccount, DavSyncReport)> {
        let client = Client::new(url, username, password).map_err(|e| match e {
            rustlook_dav::Error::Url(u) => crate::Error::from(rustlook_core::Error::Invalid(
                format!("dirección no válida: {u}"),
            )),
            e => e.into(),
        })?;
        let found = client.discover().await?;
        if found.is_empty() {
            return Err(rustlook_core::Error::Invalid(
                "el servidor no tiene calendarios ni libretas para este usuario".into(),
            )
            .into());
        }
        let account = self.store().add_dav_account(name, url, username)?;
        let kind = SecretKind::DavPassword { dav_account_id: account.id };
        let label = format!("Rustlook: {} ({})", account.name, account.username);
        if let Err(e) = self.secrets.set(&kind, &label, password).await {
            let _ = self.store().delete_dav_account(account.id);
            return Err(e.into());
        }
        let report = self.sync_dav(account.id).await?;
        Ok((self.store().dav_account(account.id)?, report))
    }

    /// Enlaza el calendario y los contactos de una cuenta de Google ya añadida (entra con
    /// su token OAuth) y los sincroniza. Si falta el permiso, pide volver a autorizar.
    pub async fn link_google(&self, mail_account_id: i64) -> Result<(DavAccount, DavSyncReport)> {
        let account = self.store().account(mail_account_id)?;
        if account.auth != (AuthMethod::OAuth { provider: OAuthProvider::Google }) {
            return Err(rustlook_core::Error::Invalid(
                "solo las cuentas de Google con inicio de sesión en el navegador".into(),
            )
            .into());
        }
        if self.dav_accounts()?.iter().any(|a| a.mail_account_id == Some(mail_account_id)) {
            return Err(rustlook_core::Error::Invalid(format!(
                "el calendario de {} ya está enlazado",
                account.email
            ))
            .into());
        }
        let dav = self.store().add_dav_account_for(
            &format!("Google · {}", account.email),
            &self.endpoints().google_caldav,
            &account.email,
            Some(mail_account_id),
        )?;
        match self.sync_dav(dav.id).await {
            Ok(r) => Ok((self.store().dav_account(dav.id)?, r)),
            Err(e) => {
                let _ = self.store().delete_dav_account(dav.id);
                Err(e)
            }
        }
    }

    /// Borra la cuenta y sus datos de aquí (no toca el servidor).
    pub async fn remove_dav_account(&self, id: i64) -> Result<()> {
        let linked = self.store().dav_account(id)?.mail_account_id.is_some();
        self.store().delete_dav_account(id)?;
        if !linked {
            self.secrets.delete(&SecretKind::DavPassword { dav_account_id: id }).await?;
        }
        Ok(())
    }

    /// Sincroniza todas las cuentas DAV. Devuelve el resultado de cada una.
    pub async fn sync_all_dav(&self) -> Vec<(i64, Result<DavSyncReport>)> {
        let ids: Vec<i64> =
            self.dav_accounts().map(|v| v.into_iter().map(|a| a.id).collect()).unwrap_or_default();
        let mut out = Vec::new();
        for id in ids {
            out.push((id, self.sync_dav(id).await));
        }
        out
    }

    pub async fn sync_dav(&self, id: i64) -> Result<DavSyncReport> {
        let _guard = self.dav_sync.lock().await;
        let account = self.store().dav_account(id)?;
        let remote = match account.mail_account_id {
            None => {
                let password = self
                    .secrets
                    .get(&SecretKind::DavPassword { dav_account_id: id })
                    .await?
                    .ok_or(crate::Error::MissingPassword(id))?;
                let client = Client::new(&account.url, &account.username, &password)?;
                let found = client.discover().await?;
                (client, found)
            }
            Some(mail) => {
                let m = self.store().account(mail)?;
                let Credential::OAuth2(token) = self.account_credential(&m).await? else {
                    return Err(crate::Error::ReauthRequired(mail));
                };
                let ep = self.endpoints();
                let roots = [
                    format!("{}{}/user", ep.google_caldav, m.email),
                    format!("{}{}/", ep.google_carddav, m.email),
                ];
                let client = Client::with_auth(&account.url, Auth::Bearer(token))?;
                // Sin permiso de calendario o contactos (cuenta autorizada antes): reautorizar.
                match client.discover_from(&[&roots[0], &roots[1]]).await {
                    Ok(found) => (client, found),
                    Err(rustlook_dav::Error::Auth) => {
                        return Err(crate::Error::ReauthRequired(mail));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        };
        let (client, remote) = remote;
        let mut report = DavSyncReport::default();

        // Colecciones: crear las nuevas, quitar las que ya no están.
        for kind in [Kind::Calendar, Kind::AddressBook] {
            let sk = store_kind(kind);
            let local = self.store().dav_collections(sk, id)?;
            for (local_id, url) in local {
                if !remote.iter().any(|c| c.kind == kind && c.url == url) {
                    self.store().delete_dav_collection(sk, local_id)?;
                }
            }
        }
        for c in &remote {
            let local = self.store().ensure_dav_collection(
                store_kind(c.kind),
                id,
                &c.url,
                &c.name,
                c.color.as_deref(),
            )?;
            self.sync_collection(&client, c.kind, local, &c.url, &mut report).await?;
        }
        self.store().set_dav_last_sync(id, chrono::Utc::now())?;
        tracing::info!(dav_account = id, ?report, "sincronización DAV terminada");
        Ok(report)
    }

    async fn sync_collection(
        &self,
        client: &Client,
        kind: Kind,
        local: i64,
        url: &str,
        report: &mut DavSyncReport,
    ) -> Result<()> {
        let sk = store_kind(kind);

        // 1) Borrados de aquí.
        let tombstones = self.store().tombstones(sk, local)?;
        for t in tombstones {
            match client.delete(&t.href, t.etag.as_deref()).await {
                Ok(()) => report.deleted += 1,
                // Cambió allí: gana el servidor y volverá a bajar.
                Err(rustlook_dav::Error::Conflict) => {}
                Err(e) => return Err(e.into()),
            }
            self.store().remove_tombstone(t.id)?;
        }

        // 2) Cambios de aquí.
        let items = self.store().sync_items(sk, local)?;
        for item in items.iter().filter(|i| i.dirty) {
            let body = match self.render(kind, item.id) {
                Ok(b) => b,
                Err(e) => {
                    tracing::warn!(id = item.id, "no se pudo preparar para subir: {e}");
                    continue;
                }
            };
            let href =
                item.href.clone().unwrap_or_else(|| format!("{url}{}", file_name(&item.uid, kind)));
            match client.put(&href, kind, body, item.etag.as_deref()).await {
                Ok(etag) => {
                    self.store().mark_synced(sk, item.id, &href, etag.as_deref())?;
                    report.uploaded += 1;
                }
                Err(rustlook_dav::Error::Conflict) => {
                    // Gana el servidor: se deja limpio y el paso 3 lo sobrescribe.
                    // Si era nuevo (sin href) y ya existía uno con ese nombre, se bajará.
                    let etag = item.etag.as_deref().or(Some("conflicto"));
                    self.store().mark_synced(sk, item.id, &href, etag)?;
                }
                Err(e) => return Err(e.into()),
            }
        }

        // 3) Cambios de allí.
        let remote = client.list(url).await?;
        let by_href: HashMap<String, &str> =
            remote.iter().map(|r| (same_url(&r.url), r.etag.as_str())).collect();
        let items = self.store().sync_items(sk, local)?;
        let mut known: HashMap<String, &SyncItem> = HashMap::new();
        for item in &items {
            let Some(href) = item.href.as_deref() else { continue };
            let key = same_url(href);
            if by_href.contains_key(&key) {
                known.insert(key, item);
            } else if !item.dirty {
                self.store().delete_synced(sk, item.id)?;
                report.deleted += 1;
            }
        }
        let wanted: Vec<String> = remote
            .iter()
            .filter(|r| {
                known.get(&same_url(&r.url)).is_none_or(|i| i.etag.as_deref() != Some(&r.etag))
            })
            .map(|r| r.url.clone())
            .collect();
        for chunk in wanted.chunks(50) {
            for res in client.multiget(url, kind, chunk).await? {
                let Some(data) = res.data.as_deref() else { continue };
                let saved = match kind {
                    Kind::Calendar => ical::parse_event(data).map(|e| {
                        self.store().upsert_remote_event(
                            &res.url,
                            Some(&res.etag),
                            &NewEvent {
                                calendar_id: local,
                                uid: e.uid,
                                summary: e.summary,
                                description: e.description,
                                location: e.location,
                                start: e.start,
                                end: e.end,
                                all_day: e.all_day,
                                rrule: e.rrule,
                            },
                        )
                    }),
                    Kind::AddressBook => vcard::parse_card(data).map(|c| {
                        self.store().upsert_remote_contact(
                            &res.url,
                            Some(&res.etag),
                            &NewContact {
                                address_book_id: local,
                                uid: c.uid,
                                full_name: c.full_name,
                                emails: c.emails,
                                phones: c.phones,
                                organization: c.organization,
                                notes: c.notes,
                            },
                        )
                    }),
                };
                match saved {
                    Some(Ok(_)) => report.downloaded += 1,
                    Some(Err(e)) => tracing::warn!(url = res.url, "no se pudo guardar: {e}"),
                    None => tracing::debug!(url = res.url, "recurso que no es VEVENT/vCard"),
                }
            }
        }
        Ok(())
    }

    fn render(&self, kind: Kind, id: i64) -> Result<String> {
        Ok(match kind {
            Kind::Calendar => {
                let e = self.store().event(id)?.event;
                ical::to_ics(&ical::IcalEvent {
                    uid: e.uid,
                    summary: e.summary,
                    description: e.description,
                    location: e.location,
                    start: e.start,
                    end: e.end,
                    all_day: e.all_day,
                    rrule: e.rrule,
                })
            }
            Kind::AddressBook => {
                let c = self.store().contact(id)?.contact;
                vcard::to_vcf(&vcard::Card {
                    uid: c.uid,
                    full_name: c.full_name,
                    emails: c.emails,
                    phones: c.phones,
                    organization: c.organization,
                    notes: c.notes,
                })
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_names() {
        assert_eq!(same_url("https://h/a/x%40y.ics"), "https://h/a/x@y.ics");
        assert_eq!(same_url("https://h/a/100%"), "https://h/a/100%");
        assert_eq!(file_name("ab12@rustlook", Kind::Calendar), "ab12-rustlook.ics");
        assert_eq!(file_name("a/b c", Kind::AddressBook), "a-b-c.vcf");
    }
}
