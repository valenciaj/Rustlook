// SPDX-License-Identifier: GPL-3.0-or-later
//! Sincronización CalDAV/CardDAV en los dos sentidos.
//!
//! Por cada colección: 1) borra en el servidor lo borrado aquí, 2) sube lo cambiado
//! aquí (`dirty`), 3) baja lo cambiado allí. Si los dos lados cambiaron lo mismo, gana
//! el servidor (la subida falla con 412 y en el paso 3 se baja su versión).

use crate::graph::{self, Graph, Item};
use crate::{Result, Service};
use rustlook_core::{
    AuthMethod, Credential, DavAccount, NewContact, NewEvent, NewTask, OAuthProvider,
};
use rustlook_dav::{Auth, Client, Collection, Kind, ical, vcard};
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

    /// Enlaza el calendario y los contactos de una cuenta de Google o Microsoft 365 ya
    /// añadida (entra con su token OAuth) y los sincroniza. Si falta el permiso, pide
    /// volver a autorizar.
    pub async fn link_cloud(&self, mail_account_id: i64) -> Result<(DavAccount, DavSyncReport)> {
        let account = self.store().account(mail_account_id)?;
        let ep = self.endpoints();
        let (label, url) = match account.auth {
            AuthMethod::OAuth { provider: OAuthProvider::Google } => ("Google", ep.google_caldav),
            AuthMethod::OAuth { provider: OAuthProvider::Microsoft } => ("Microsoft", ep.graph),
            AuthMethod::Password => {
                return Err(rustlook_core::Error::Invalid(
                    "solo cuentas de Google o Microsoft con inicio de sesión en el navegador"
                        .into(),
                )
                .into());
            }
        };
        if self.dav_accounts()?.iter().any(|a| a.mail_account_id == Some(mail_account_id)) {
            return Err(rustlook_core::Error::Invalid(format!(
                "el calendario de {} ya está enlazado",
                account.email
            ))
            .into());
        }
        let dav = self.store().add_dav_account_for(
            &format!("{label} · {}", account.email),
            &url,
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
        let (remote, found) = self.connect_remote(&account).await?;
        let mut report = DavSyncReport::default();

        // Colecciones: crear las nuevas, quitar las que ya no están.
        for kind in [Kind::Calendar, Kind::AddressBook] {
            let sk = store_kind(kind);
            let local = self.store().dav_collections(sk, id)?;
            for (local_id, url) in local {
                if !found.iter().any(|c| c.kind == kind && c.url == url) {
                    self.store().delete_dav_collection(sk, local_id)?;
                }
            }
        }
        for c in &found {
            let local = self.store().ensure_dav_collection(
                store_kind(c.kind),
                id,
                &c.url,
                &c.name,
                c.color.as_deref(),
            )?;
            if c.kind == Kind::Calendar {
                self.store().set_calendar_components(local, c.events, c.tasks)?;
            }
            // Tareas solo por CalDAV (Google no las admite y lo dice al descubrir).
            let tasks = c.tasks && matches!(remote, Remote::Dav(..));
            self.sync_collection(&remote, c.kind, local, &c.url, tasks, &mut report)
                .await
                .map_err(|e| remote.auth_error(e))?;
        }
        self.store().set_dav_last_sync(id, chrono::Utc::now())?;
        tracing::info!(dav_account = id, ?report, "sincronización terminada");
        Ok(report)
    }

    /// Conecta con el servidor que toque y devuelve sus colecciones.
    async fn connect_remote(&self, account: &DavAccount) -> Result<(Remote, Vec<Collection>)> {
        let Some(mail) = account.mail_account_id else {
            let password = self
                .secrets
                .get(&SecretKind::DavPassword { dav_account_id: account.id })
                .await?
                .ok_or(crate::Error::MissingPassword(account.id))?;
            let client = Client::new(&account.url, &account.username, &password)?;
            let found = client.discover().await?;
            return Ok((Remote::Dav(client, None), found));
        };
        let m = self.store().account(mail)?;
        let ep = self.endpoints();
        let remote = match m.auth {
            AuthMethod::OAuth { provider: OAuthProvider::Google } => {
                let Credential::OAuth2(token) = self.account_credential(&m).await? else {
                    return Err(crate::Error::ReauthRequired(mail));
                };
                Remote::Dav(Client::with_auth(&account.url, Auth::Bearer(token))?, Some(mail))
            }
            AuthMethod::OAuth { provider: OAuthProvider::Microsoft } => {
                Remote::Graph(Graph::new(&ep.graph, self.graph_token(&m).await?), mail)
            }
            AuthMethod::Password => return Err(crate::Error::ReauthRequired(mail)),
        };
        // Sin permiso de calendario o contactos (cuenta autorizada antes): reautorizar.
        let found = match &remote {
            Remote::Dav(c, _) => {
                let roots = [
                    format!("{}{}/user", ep.google_caldav, m.email),
                    format!("{}{}/", ep.google_carddav, m.email),
                ];
                c.discover_from(&[&roots[0], &roots[1]]).await.map_err(crate::Error::from)
            }
            Remote::Graph(g, _) => g.collections().await.map_err(crate::Error::from),
        };
        let found = found.map_err(|e| remote.auth_error(e))?;
        Ok((remote, found))
    }

    async fn sync_collection(
        &self,
        remote: &Remote,
        kind: Kind,
        local: i64,
        url: &str,
        tasks: bool,
        report: &mut DavSyncReport,
    ) -> Result<()> {
        let sk = store_kind(kind);
        // Tablas que van a esta colección: eventos (y tareas) o contactos.
        let tables: &[DavCollection] =
            if tasks { &[sk, DavCollection::Tasks] } else { std::slice::from_ref(&sk) };

        // 1) Borrados de aquí.
        let tombstones = self.store().tombstones(sk, local)?;
        for t in tombstones {
            match remote.delete(kind, &t.href, t.etag.as_deref()).await {
                Ok(true) => report.deleted += 1,
                // Cambió allí: gana el servidor y volverá a bajar.
                Ok(false) => {}
                Err(e) => return Err(e),
            }
            self.store().remove_tombstone(t.id)?;
        }

        // 2) Cambios de aquí.
        for &table in tables {
            self.upload(remote, kind, table, local, url, report).await?;
        }

        // 3) Cambios de allí.
        let listed = remote.list(kind, url).await?;
        let by_href: HashMap<String, &str> =
            listed.iter().map(|(h, e, _)| (same_url(h), e.as_str())).collect();
        let mut items: Vec<(DavCollection, SyncItem)> = Vec::new();
        for &table in tables {
            items.extend(self.store().sync_items(table, local)?.into_iter().map(|i| (table, i)));
        }
        let mut known: HashMap<String, &SyncItem> = HashMap::new();
        for (table, item) in &items {
            let Some(href) = item.href.as_deref() else { continue };
            let key = same_url(href);
            if by_href.contains_key(&key) {
                known.insert(key, item);
            } else if !item.dirty {
                self.store().delete_synced(*table, item.id)?;
                report.deleted += 1;
            }
        }
        let changed: Vec<&(String, String, Option<Item>)> = listed
            .iter()
            .filter(|(h, e, _)| {
                known.get(&same_url(h)).is_none_or(|i| i.etag.as_deref() != Some(e))
            })
            .collect();
        let mut got: Vec<(String, String, Item)> = changed
            .iter()
            .filter_map(|(h, e, i)| i.clone().map(|i| (h.clone(), e.clone(), i)))
            .collect();
        if let Remote::Dav(client, _) = remote {
            let urls: Vec<String> =
                changed.iter().filter(|c| c.2.is_none()).map(|c| c.0.clone()).collect();
            for chunk in urls.chunks(50) {
                for res in client.multiget(url, kind, chunk).await? {
                    let Some(data) = res.data.as_deref() else { continue };
                    let item = match kind {
                        Kind::Calendar => ical::parse_event(data)
                            .map(Item::Event)
                            .or_else(|| ical::parse_todo(data).filter(|_| tasks).map(Item::Todo)),
                        Kind::AddressBook => vcard::parse_card(data).map(Item::Card),
                    };
                    match item {
                        Some(i) => got.push((res.url, res.etag, i)),
                        None => {
                            tracing::debug!(url = res.url, "recurso que no es VEVENT/VTODO/vCard")
                        }
                    }
                }
            }
        }
        for (href, etag, item) in got {
            let saved = match item {
                Item::Event(e) => self.store().upsert_remote_event(
                    &href,
                    Some(&etag),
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
                ),
                Item::Todo(t) => self.store().upsert_remote_task(
                    &href,
                    Some(&etag),
                    &NewTask {
                        calendar_id: local,
                        uid: t.uid,
                        summary: t.summary,
                        description: t.description,
                        due: t.due,
                        all_day: t.all_day,
                        priority: t.priority,
                        status: t.status,
                        percent: t.percent,
                        completed: t.completed,
                    },
                ),
                Item::Card(c) => self.store().upsert_remote_contact(
                    &href,
                    Some(&etag),
                    &NewContact {
                        address_book_id: local,
                        uid: c.uid,
                        full_name: c.full_name,
                        emails: c.emails,
                        phones: c.phones,
                        organization: c.organization,
                        notes: c.notes,
                    },
                ),
            };
            match saved {
                Ok(_) => report.downloaded += 1,
                Err(e) => tracing::warn!(href, "no se pudo guardar: {e}"),
            }
        }
        Ok(())
    }

    /// Sube lo cambiado aquí de una tabla (eventos, tareas o contactos).
    async fn upload(
        &self,
        remote: &Remote,
        kind: Kind,
        sk: DavCollection,
        local: i64,
        url: &str,
        report: &mut DavSyncReport,
    ) -> Result<()> {
        let items = self.store().sync_items(sk, local)?;
        for item in items.iter().filter(|i| i.dirty) {
            let data = match self.render(sk, item.id) {
                Ok(b) => b,
                Err(e) => {
                    tracing::warn!(id = item.id, "no se pudo preparar para subir: {e}");
                    continue;
                }
            };
            match remote.put(kind, url, item, &data).await? {
                Some((href, etag)) => {
                    self.store().mark_synced(sk, item.id, &href, etag.as_deref())?;
                    report.uploaded += 1;
                }
                None => {
                    // Gana el servidor: se deja limpio y el paso 3 lo sobrescribe.
                    // Si era nuevo y ya existía uno con ese nombre, se bajará.
                    let href =
                        item.href.clone().unwrap_or_else(|| remote.new_href(kind, url, &item.uid));
                    let etag = item.etag.as_deref().or(Some("conflicto"));
                    self.store().mark_synced(sk, item.id, &href, etag)?;
                }
            }
        }

        Ok(())
    }

    fn render(&self, sk: DavCollection, id: i64) -> Result<Item> {
        Ok(match sk {
            DavCollection::Tasks => {
                let t = self.store().task(id)?.task;
                Item::Todo(ical::IcalTodo {
                    uid: t.uid,
                    summary: t.summary,
                    description: t.description,
                    due: t.due,
                    all_day: t.all_day,
                    priority: t.priority,
                    status: t.status,
                    percent: t.percent,
                    completed: t.completed,
                })
            }
            DavCollection::Calendar => {
                let e = self.store().event(id)?.event;
                Item::Event(ical::IcalEvent {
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
            DavCollection::AddressBook => {
                let c = self.store().contact(id)?.contact;
                Item::Card(vcard::Card {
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

/// Servidor de calendario y contactos: CalDAV/CardDAV (con la cuenta de correo de
/// Google si va enlazada) o Microsoft Graph.
enum Remote {
    Dav(Client, Option<i64>),
    Graph(Graph, i64),
}

impl Remote {
    /// Sin permiso en una cuenta enlazada: hay que volver a autorizarla.
    fn auth_error(&self, e: crate::Error) -> crate::Error {
        let mail = match self {
            Remote::Dav(_, m) => *m,
            Remote::Graph(_, m) => Some(*m),
        };
        match (e, mail) {
            (crate::Error::Dav(rustlook_dav::Error::Auth), Some(m))
            | (crate::Error::Graph(graph::Error::Auth), Some(m)) => crate::Error::ReauthRequired(m),
            (e, _) => e,
        }
    }

    fn new_href(&self, kind: Kind, collection: &str, uid: &str) -> String {
        match self {
            Remote::Dav(..) => format!("{collection}{}", file_name(uid, kind)),
            // En Graph el id lo pone el servidor.
            Remote::Graph(..) => format!("pendiente:{uid}"),
        }
    }

    /// `Ok(false)`: cambió en el servidor (gana el servidor).
    async fn delete(&self, kind: Kind, href: &str, etag: Option<&str>) -> Result<bool> {
        let r = match self {
            Remote::Dav(c, _) => match c.delete(href, etag).await {
                Err(rustlook_dav::Error::Conflict) => return Ok(false),
                r => r.map_err(crate::Error::from),
            },
            Remote::Graph(g, _) => match g.delete(kind, href, etag).await {
                Err(graph::Error::Conflict) => return Ok(false),
                r => r.map_err(crate::Error::from),
            },
        };
        r.map(|_| true)
    }

    /// Sube un elemento. `None`: conflicto (gana el servidor).
    async fn put(
        &self,
        kind: Kind,
        collection: &str,
        item: &SyncItem,
        data: &Item,
    ) -> Result<Option<(String, Option<String>)>> {
        match self {
            Remote::Dav(c, _) => {
                let href =
                    item.href.clone().unwrap_or_else(|| self.new_href(kind, collection, &item.uid));
                let body = match data {
                    Item::Event(e) => ical::to_ics(e),
                    Item::Todo(t) => ical::todo_to_ics(t),
                    Item::Card(c) => vcard::to_vcf(c),
                };
                match c.put(&href, kind, body, item.etag.as_deref()).await {
                    Ok(etag) => Ok(Some((href, etag))),
                    Err(rustlook_dav::Error::Conflict) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            }
            Remote::Graph(g, _) => {
                let id = item.href.as_deref().filter(|h| !h.starts_with("pendiente:"));
                match g.put(collection, id, item.etag.as_deref(), data).await {
                    Ok((id, etag)) => Ok(Some((id, etag))),
                    Err(graph::Error::Conflict) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            }
        }
    }

    /// `(href, etag, datos si ya vienen)`.
    async fn list(
        &self,
        kind: Kind,
        collection: &str,
    ) -> Result<Vec<(String, String, Option<Item>)>> {
        match self {
            Remote::Dav(c, _) => {
                Ok(c.list(collection).await?.into_iter().map(|r| (r.url, r.etag, None)).collect())
            }
            Remote::Graph(g, _) => Ok(g.list(kind, collection).await?),
        }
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
