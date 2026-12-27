// SPDX-License-Identifier: GPL-3.0-or-later
//! Two-way CalDAV/CardDAV sync.
//!
//! For each collection: 1) delete on the server what was deleted here, 2) upload what
//! changed here (`dirty`), 3) download what changed there. If both sides changed the
//! same thing, the server wins (the upload fails with 412 and step 3 downloads its version).
//!
//! Step 3 only asks for what has changed: nothing if the collection has the same version (CTag),
//! or what the server lists since the last sync-token. If it has neither, or after a conflict, the
//! versions of all the resources are compared. When it runs is in `live.rs`.

use crate::graph::{self, Graph, Item};
use crate::{Result, Service};
use rustlook_core::{
    AuthMethod, Credential, DavAccount, NewContact, NewEvent, NewTask, OAuthProvider,
};
use rustlook_dav::{Auth, Client, Collection, Kind, ical, vcard};
use rustlook_i18n::{tr, trf};
use rustlook_secrets::SecretKind;
use rustlook_store::{CollectionState, DavCollection, SyncItem};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Result of a sync.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DavSyncReport {
    /// Events and contacts downloaded or updated from the server.
    pub downloaded: usize,
    /// Uploaded to the server.
    pub uploaded: usize,
    /// Deleted (here or there).
    pub deleted: usize,
}

fn store_kind(k: Kind) -> DavCollection {
    match k {
        Kind::Calendar => DavCollection::Calendar,
        Kind::AddressBook => DavCollection::AddressBook,
    }
}

/// With more changes than these, Graph's whole list is downloaded instead of one by one.
const GRAPH_ONE_BY_ONE: usize = 20;

/// What a collection has on the server.
struct Listing {
    /// `(href, etag, data if already included)`.
    items: Vec<(String, String, Option<Item>)>,
    /// `None`: `items` is the whole collection. `Some`: `items` is only what has changed and this,
    /// what is gone (see `same_url`).
    removed: Option<HashSet<String>>,
    /// To continue from here next time.
    token: Option<String>,
}

/// Provisional `href` of an item that Graph has not given an id yet.
const PENDING: &str = "pending:";

/// Versions up to 0.1.0 stored the prefix in Spanish.
fn is_pending(href: &str) -> bool {
    href.starts_with(PENDING) || href.starts_with("pendiente:")
}

/// Safe file name derived from the UID.
fn file_name(uid: &str, kind: Kind) -> String {
    let safe: String = uid
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '-' })
        .collect();
    format!("{safe}.{}", if kind == Kind::Calendar { "ics" } else { "vcf" })
}

/// URL with the `%XX` decoded, to compare what we store with what the server lists (one may
/// write `@` and the other `%40`).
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

    /// Checks the server, adds the account, stores the password and syncs.
    pub async fn add_dav_account(
        &self,
        name: &str,
        url: &str,
        username: &str,
        password: &str,
    ) -> Result<(DavAccount, DavSyncReport)> {
        let client = Client::new(url, username, password).map_err(|e| match e {
            rustlook_dav::Error::Url(u) => crate::Error::from(rustlook_core::Error::Invalid(trf!(
                "invalid address: {u}",
                u = u
            ))),
            e => e.into(),
        })?;
        let found = client.discover().await?;
        if found.is_empty() {
            return Err(rustlook_core::Error::Invalid(
                tr("the server has no calendars or address books for this user").into(),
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

    /// Links the calendar and contacts of an already added Google or Microsoft 365 account
    /// (signing in with its OAuth token) and syncs them. If the permission is missing, asks to
    /// authorise again.
    pub async fn link_cloud(&self, mail_account_id: i64) -> Result<(DavAccount, DavSyncReport)> {
        let account = self.store().account(mail_account_id)?;
        let ep = self.endpoints();
        let (label, url) = match account.auth {
            AuthMethod::OAuth { provider: OAuthProvider::Google } => ("Google", ep.google_caldav),
            AuthMethod::OAuth { provider: OAuthProvider::Microsoft } => ("Microsoft", ep.graph),
            AuthMethod::Password => {
                return Err(rustlook_core::Error::Invalid(
                    tr("only Google or Microsoft accounts with browser sign-in").into(),
                )
                .into());
            }
        };
        if self.dav_accounts()?.iter().any(|a| a.mail_account_id == Some(mail_account_id)) {
            return Err(rustlook_core::Error::Invalid(trf!(
                "the calendar of {} is already linked",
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

    /// Deletes the account and its data from here (does not touch the server).
    pub async fn remove_dav_account(&self, id: i64) -> Result<()> {
        let linked = self.store().dav_account(id)?.mail_account_id.is_some();
        self.store().delete_dav_account(id)?;
        if !linked {
            self.secrets.delete(&SecretKind::DavPassword { dav_account_id: id }).await?;
        }
        Ok(())
    }

    /// Syncs every DAV account. Returns the result of each one.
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

        // Collections: create the new ones, remove those that are gone.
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
            // Tasks only over CalDAV (Google does not support them and says so on discovery).
            let tasks = c.tasks && matches!(remote, Remote::Dav(..));
            match self.sync_collection(&remote, c, local, tasks, &mut report).await {
                // Deleted there since the list was requested: next time it will not be in it.
                Err(crate::Error::Dav(rustlook_dav::Error::Status(s))) if s.as_u16() == 404 => {
                    tracing::info!(url = c.url, "the collection is gone");
                }
                r => r.map_err(|e| remote.auth_error(e))?,
            }
        }
        self.store().set_dav_last_sync(id, chrono::Utc::now())?;
        tracing::info!(dav_account = id, ?report, "sync finished");
        Ok(report)
    }

    /// Connects to the right server and returns its collections.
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
        // No calendar or contacts permission (account authorised earlier): reauthorise.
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
        collection: &Collection,
        local: i64,
        tasks: bool,
        report: &mut DavSyncReport,
    ) -> Result<()> {
        let (kind, url) = (collection.kind, collection.url.as_str());
        let sk = store_kind(kind);
        // The server refused something: its version has to be found even if it is not recent.
        let mut full = false;
        let uploaded_before = report.uploaded;
        // Tables that go into this collection: events (and tasks) or contacts.
        let tables: &[DavCollection] =
            if tasks { &[sk, DavCollection::Tasks] } else { std::slice::from_ref(&sk) };

        // 1) Deletions from here.
        let tombstones = self.store().tombstones(sk, local)?;
        for t in tombstones {
            match remote.delete(kind, &t.href, t.etag.as_deref()).await {
                Ok(true) => report.deleted += 1,
                // It changed there: the server wins and it will be downloaded again.
                Ok(false) => full = true,
                Err(e) => return Err(e),
            }
            self.store().remove_tombstone(t.id)?;
        }

        // 2) Changes from here.
        for &table in tables {
            full |= self.upload(remote, kind, table, local, url, report).await?;
        }

        // 3) Changes from there.
        // After updating from a version without notices, everything is read once more.
        let reread = kind == Kind::Calendar && !self.store().calendar_reminders_read(local)?;
        full |= reread;
        let saved = self.store().collection_state(sk, local)?;
        if !full
            && report.uploaded == uploaded_before
            && saved.version.is_some()
            && saved.version == collection.version
        {
            return Ok(());
        }
        let since = saved.token.as_deref().filter(|_| !full);
        let Listing { items: listed, removed, token } = remote.list(kind, url, since).await?;
        let state = CollectionState {
            version: collection.version.clone(),
            // From before listing: what changed meanwhile is asked for next time.
            token: token.or_else(|| collection.token.clone()),
        };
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
            } else if !item.dirty && removed.as_ref().is_none_or(|r| r.contains(&key)) {
                self.store().delete_synced(*table, item.id)?;
                report.deleted += 1;
            }
        }
        let changed: Vec<&(String, String, Option<Item>)> = listed
            .iter()
            .filter(|(h, e, _)| {
                reread || known.get(&same_url(h)).is_none_or(|i| i.etag.as_deref() != Some(e))
            })
            .collect();
        let mut got: Vec<(String, String, Item)> = changed
            .iter()
            .filter_map(|(h, e, i)| i.clone().map(|i| (h.clone(), e.clone(), i)))
            .collect();
        if let Remote::Graph(g, _) = remote {
            let ids: HashSet<&str> =
                changed.iter().filter(|c| c.2.is_none()).map(|c| c.0.as_str()).collect();
            if ids.len() > GRAPH_ONE_BY_ONE {
                let all = g.list(kind, url).await?.into_iter();
                got.extend(
                    all.filter(|(id, ..)| ids.contains(id.as_str()))
                        .filter_map(|(id, etag, item)| Some((id, etag, item?))),
                );
            } else {
                for id in ids {
                    got.extend(g.get(kind, id).await?);
                }
            }
        }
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
                            tracing::debug!(
                                url = res.url,
                                "resource that is not VEVENT/VTODO/vCard"
                            )
                        }
                    }
                }
            }
        }
        let mut all_saved = true;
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
                        reminder: e.reminder,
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
                Err(e) => {
                    all_saved = false;
                    tracing::warn!(href, "could not store: {e}");
                }
            }
        }
        if reread {
            self.store().set_calendar_reminders_read(local)?;
        }
        // If something could not be stored, everything is compared again next time.
        let state = if all_saved { state } else { CollectionState::default() };
        if state != saved {
            self.store().set_collection_state(sk, local, &state)?;
        }
        Ok(())
    }

    /// Uploads what changed here in one table (events, tasks or contacts). Returns whether the
    /// server refused something because it had changed there too.
    async fn upload(
        &self,
        remote: &Remote,
        kind: Kind,
        sk: DavCollection,
        local: i64,
        url: &str,
        report: &mut DavSyncReport,
    ) -> Result<bool> {
        let mut refused = false;
        let items = self.store().sync_items(sk, local)?;
        for item in items.iter().filter(|i| i.dirty) {
            let data = match self.render(sk, item.id) {
                Ok(b) => b,
                Err(e) => {
                    tracing::warn!(id = item.id, "could not prepare for upload: {e}");
                    continue;
                }
            };
            match remote.put(kind, url, item, &data).await? {
                Some((href, etag)) => {
                    self.store().mark_synced(sk, item.id, &href, etag.as_deref())?;
                    report.uploaded += 1;
                }
                None => {
                    refused = true;
                    // The server wins: it is left clean and step 3 overwrites it. If it was new and
                    // one with that name already existed, it will be downloaded.
                    let href =
                        item.href.clone().unwrap_or_else(|| remote.new_href(kind, url, &item.uid));
                    let etag = item.etag.as_deref().or(Some("conflict"));
                    self.store().mark_synced(sk, item.id, &href, etag)?;
                }
            }
        }

        Ok(refused)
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
                    reminder: e.reminder,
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

/// Calendar and contacts server: CalDAV/CardDAV (with the Google mail account if linked) or
/// Microsoft Graph.
enum Remote {
    Dav(Client, Option<i64>),
    Graph(Graph, i64),
}

impl Remote {
    /// No permission on a linked account: it must be authorised again.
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
            // In Graph the server assigns the id.
            Remote::Graph(..) => format!("{PENDING}{uid}"),
        }
    }

    /// `Ok(false)`: it changed on the server (the server wins).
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

    /// Uploads an item. `None`: conflict (the server wins).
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
                let id = item.href.as_deref().filter(|h| !is_pending(h));
                match g.put(collection, id, item.etag.as_deref(), data).await {
                    Ok((id, etag)) => Ok(Some((id, etag))),
                    Err(graph::Error::Conflict) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            }
        }
    }

    /// What has changed since the token `since` or, without it or if the server does not accept
    /// it, the whole collection.
    async fn list(&self, kind: Kind, collection: &str, since: Option<&str>) -> Result<Listing> {
        let whole = |items| Listing { items, removed: None, token: None };
        let c = match self {
            Remote::Dav(c, _) => c,
            Remote::Graph(g, _) => {
                let items = g.versions(kind, collection).await?;
                // Without versions there is nothing to compare: with the content, then.
                return Ok(whole(if items.iter().any(|i| i.1.is_empty()) {
                    g.list(kind, collection).await?
                } else {
                    items
                }));
            }
        };
        let plain = |v: Vec<rustlook_dav::Resource>| {
            v.into_iter().map(|r| (r.url, r.etag, None)).collect::<Vec<_>>()
        };
        if let Some(token) = since {
            match c.changes(collection, token).await {
                Ok(ch) => {
                    return Ok(Listing {
                        items: plain(ch.changed),
                        removed: Some(ch.removed.iter().map(|u| same_url(u)).collect()),
                        token: Some(ch.token),
                    });
                }
                // Without a connection the list would fail too.
                Err(e @ rustlook_dav::Error::Http(_)) => return Err(e.into()),
                // Expired token, usually (RFC 6578 answers it with a 403).
                Err(e) => tracing::debug!(collection, "whole list instead of changes: {e}"),
            }
        }
        Ok(whole(plain(c.list(collection).await?)))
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
