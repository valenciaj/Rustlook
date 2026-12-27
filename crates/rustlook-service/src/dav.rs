// SPDX-License-Identifier: GPL-3.0-or-later
//! Two-way CalDAV/CardDAV sync.
//!
//! For each collection: 1) delete on the server what was deleted here, 2) upload what
//! changed here (`dirty`), 3) download what changed there. If both sides changed an item, the
//! server rejects the upload (412), step 3 merges its version with ours field by field and
//! 4) the result is uploaded. If they changed the same field, `[calendar] conflicts` says which
//! one is used and the other waits to be reviewed (`Store::sync_conflicts`).
//!
//! Step 3 only asks for what has changed: nothing if the collection has the same version (CTag),
//! or what the server lists since the last sync-token. If it has neither, or after a conflict, the
//! versions of all the resources are compared. When it runs is in `live.rs`.

use crate::graph::{self, Graph, Item, Listed};
use crate::{Result, Service};
use chrono::{DateTime, Utc};
use futures_util::stream::{self, StreamExt};
use rustlook_core::{
    AuthMethod, Credential, DavAccount, NewContact, NewEvent, NewTask, OAuthProvider,
};
use rustlook_dav::update::{update_ics, update_todo_ics};
use rustlook_dav::{Auth, Client, Collection, Kind, ical, vcard};
use rustlook_i18n::{tr, trf};
use rustlook_secrets::SecretKind;
use rustlook_store::{CollectionState, DavCollection, Gone, Saved, SyncItem};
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
    /// Changed on both sides and combined.
    pub merged: usize,
    /// Of those, the ones where both had changed the same: one version is waiting to be reviewed.
    pub conflicts: usize,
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
    items: Vec<Listed>,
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
        let r = self.connect_and_sync_dav(id).await;
        self.webhook_sync_result(rustlook_store::WebhookSource::Dav(id), &r);
        r
    }

    async fn connect_and_sync_dav(&self, id: i64) -> Result<DavSyncReport> {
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

    /// Client of an account that signs in with a password.
    pub(crate) async fn password_client(&self, account: &DavAccount) -> Result<Client> {
        let password = self
            .secrets
            .get(&SecretKind::DavPassword { dav_account_id: account.id })
            .await?
            .ok_or(crate::Error::MissingPassword(account.id))?;
        Ok(Client::new(&account.url, &account.username, &password)?)
    }

    /// Connects to the right server and returns its collections.
    async fn connect_remote(&self, account: &DavAccount) -> Result<(Remote, Vec<Collection>)> {
        let Some(mail) = account.mail_account_id else {
            let client = self.password_client(account).await?;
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
        let mut changed_there: HashMap<String, serde_json::Value> = HashMap::new();
        for t in tombstones {
            if remote.delete(kind, &t.href, t.etag.as_deref()).await? {
                report.deleted += 1;
            } else {
                full = true;
                if let Some(base) = t.base {
                    // Step 3 sees whether what changed there matters.
                    changed_there.insert(same_url(&t.href), base);
                }
            }
            self.store().remove_tombstone(t.id)?;
        }

        // 2) Changes from here.
        for &table in tables {
            full |= self.upload(remote, kind, table, local, url, report).await?;
        }
        let mut again = false;

        // 3) Changes from there.
        // After updating from a version without notices, categories or pictures, everything is read
        // once more.
        let reread = match kind {
            Kind::Calendar => !self.store().calendar_reminders_read(local)?,
            Kind::AddressBook => {
                let store = self.store();
                store.categories_to_read(local)? || store.photos_to_read(local)?
            }
        };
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
            listed.iter().map(|(h, e, _, _)| (same_url(h), e.as_str())).collect();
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
            } else if removed.as_ref().is_none_or(|r| r.contains(&key)) {
                match self.store().gone_remotely(*table, item.id)? {
                    Gone::Deleted => report.deleted += 1,
                    // Deleted there but changed here: it is created again.
                    Gone::Kept => again = true,
                }
            }
        }
        let changed: Vec<&Listed> = listed
            .iter()
            .filter(|(h, e, _, _)| {
                reread || known.get(&same_url(h)).is_none_or(|i| i.etag.as_deref() != Some(e))
            })
            .collect();
        let mut got: Vec<(String, String, Item, Option<DateTime<Utc>>)> = changed
            .iter()
            .filter_map(|(h, e, i, m)| i.clone().map(|i| (h.clone(), e.clone(), i, *m)))
            .collect();
        if let Remote::Graph(g, _) = remote {
            let ids: HashSet<&str> =
                changed.iter().filter(|c| c.2.is_none()).map(|c| c.0.as_str()).collect();
            if ids.len() > GRAPH_ONE_BY_ONE {
                let all = g.list(kind, url).await?.into_iter();
                got.extend(
                    all.filter(|(id, ..)| ids.contains(id.as_str()))
                        .filter_map(|(id, etag, item, at)| Some((id, etag, item?, at))),
                );
            } else {
                for id in ids {
                    if let Some((id, etag, Some(item), at)) = g.get(kind, id).await? {
                        got.push((id, etag, item, at));
                    }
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
                        Some(i) => {
                            let modified = match kind {
                                Kind::Calendar => ical::modified(data),
                                Kind::AddressBook => vcard::modified(data),
                            };
                            got.push((res.url, res.etag, i, modified));
                        }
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
        let mut photos = remote.photos(&got).await;
        let policy = self.settings().calendar.conflicts;
        // Google does not say anything about categories.
        let google = matches!(remote, Remote::Dav(_, Some(_)));
        for (href, etag, mut item, modified) in got {
            let deleted_here = changed_there.remove(&same_url(&href));
            if let Item::Card(c) = &mut item {
                self.fill_unsaid(c, local, &href, google, deleted_here.as_ref())?;
            }
            let (table, data) = to_json(item, local)?;
            if deleted_here.is_some_and(|base| rustlook_core::merge::same_content(&base, &data)) {
                // Nothing we know of has changed there: the deletion stands.
                if remote.delete(kind, &href, Some(&etag)).await? {
                    report.deleted += 1;
                    continue;
                }
            }
            let saved = {
                let store = self.store();
                store.save_remote(table, &href, Some(&etag), &data, modified, policy).and_then(
                    |saved| {
                        // If it could not be read, the one there was stays.
                        if let Some(photo) = photos.remove(&href)
                            && let Some(id) = store.remote_id(table, &href, &data)?
                        {
                            store.set_contact_photo(id, photo.as_deref())?;
                        }
                        Ok(saved)
                    },
                )
            };
            match saved {
                Ok(Saved::Stored) => report.downloaded += 1,
                Ok(Saved::Merged { pending, clash }) => {
                    report.downloaded += 1;
                    report.merged += 1;
                    report.conflicts += usize::from(clash);
                    again |= pending;
                }
                Ok(Saved::Deleted) => {}
                Err(e) => {
                    all_saved = false;
                    tracing::warn!(href, "could not store: {e}");
                }
            }
        }
        if reread && kind == Kind::Calendar {
            self.store().set_calendar_reminders_read(local)?;
        }
        if reread && kind == Kind::AddressBook {
            self.store().set_photos_read(local)?;
        }

        // If something could not be stored, everything is compared again next time.
        let state = if all_saved { state } else { CollectionState::default() };
        if state != saved {
            self.store().set_collection_state(sk, local, &state)?;
        }

        // 4) What was merged.
        if again {
            for &table in tables {
                self.upload(remote, kind, table, local, url, report).await?;
            }
        }
        Ok(())
    }

    /// What the server does not say about a contact is taken from here, so that it does not look
    /// deleted there. Few servers know about custom fields. `deleted`: how the contact was, if it
    /// has been deleted here.
    fn fill_unsaid(
        &self,
        card: &mut vcard::Card,
        local: i64,
        href: &str,
        google: bool,
        deleted: Option<&serde_json::Value>,
    ) -> Result<()> {
        use serde::Deserialize;
        let here = match deleted {
            Some(base) => NewContact::deserialize(base).map_err(corrupt)?,
            None => self.store().remote_contact(local, href, &card.uid)?.unwrap_or_default(),
        };
        if google && card.categories.is_none() {
            card.categories = Some(here.categories);
        }
        card.custom.get_or_insert(here.custom);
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
            let data = match self.store().item_json(sk, item.id) {
                Ok(d) => d,
                // Deleted since the list was made.
                Err(rustlook_store::Error::NotFound) => continue,
                Err(e) => {
                    tracing::warn!(id = item.id, "could not prepare for upload: {e}");
                    continue;
                }
            };
            let mut to_upload = from_json(sk, &data)?;
            if let Item::Card(card) = &mut to_upload {
                let store = self.store();
                if !store.contact_categories_known(item.id)? {
                    card.categories = None;
                }
                card.photo = store.contact_photo(item.id)?.map(vcard::Photo::Data);
            }
            match remote.put(kind, url, item, &to_upload).await? {
                Some((href, etag)) => {
                    let store = self.store();
                    store.mark_uploaded(sk, local, item.id, &href, etag.as_deref(), &data)?;
                    report.uploaded += 1;
                }
                None => {
                    // It changed there: it stays pending, and downloading it merges both.
                    refused = true;
                }
            }
        }

        Ok(refused)
    }
}

fn corrupt(e: serde_json::Error) -> crate::Error {
    rustlook_store::Error::Corrupt(e.to_string()).into()
}

/// Item to upload, from the JSON of the store.
fn from_json(sk: DavCollection, data: &serde_json::Value) -> Result<Item> {
    use serde::Deserialize;
    Ok(match sk {
        DavCollection::Tasks => Item::Todo(NewTask::deserialize(data).map_err(corrupt)?.into()),
        DavCollection::Calendar => {
            Item::Event(NewEvent::deserialize(data).map_err(corrupt)?.into())
        }
        DavCollection::AddressBook => {
            Item::Card(NewContact::deserialize(data).map_err(corrupt)?.into())
        }
    })
}

/// Downloaded item, as the store wants it, and its table. `local`: calendar or address book.
fn to_json(item: Item, local: i64) -> Result<(DavCollection, serde_json::Value)> {
    let (table, json) = match item {
        Item::Event(e) => (
            DavCollection::Calendar,
            serde_json::to_value(NewEvent {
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
            }),
        ),
        Item::Todo(t) => (
            DavCollection::Tasks,
            serde_json::to_value(NewTask {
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
                parent_uid: t.parent_uid,
                depends_on: t.depends_on,
                labels: t.labels,
            }),
        ),
        Item::Card(c) => (
            DavCollection::AddressBook,
            serde_json::to_value(NewContact {
                address_book_id: local,
                uid: c.uid,
                full_name: c.full_name,
                emails: c.emails,
                phones: c.phones,
                organization: c.organization,
                notes: c.notes,
                categories: c.categories.unwrap_or_default(),
                custom: c.custom.unwrap_or_default(),
            }),
        ),
    };
    Ok((table, json.map_err(corrupt)?))
}

/// Picture of the contact at `href`, or `None` if it could not be downloaded.
async fn read_photo(
    client: &Client,
    href: String,
    photo: Option<vcard::Photo>,
) -> Option<(String, Option<Vec<u8>>)> {
    let data = match photo {
        None => None,
        Some(vcard::Photo::Data(data)) => Some(data),
        Some(vcard::Photo::Link(url)) => match client.photo(&url).await {
            Ok(data) => data,
            Err(e) => {
                tracing::warn!("could not download the picture of a contact: {e}");
                return None;
            }
        },
    };
    Some((href, data))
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

    /// `Ok(false)`: it changed on the server and was not deleted.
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

    /// Uploads an item. `None`: it changed on the server and was not uploaded.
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
                // Over what the server has, so as not to lose what is not shown here.
                let now = match &item.href {
                    Some(h) => c.multiget(collection, kind, std::slice::from_ref(h)).await?,
                    None => Vec::new(),
                };
                let now = now.first().and_then(|r| r.data.as_deref());
                let body = match data {
                    Item::Event(e) => {
                        now.and_then(|n| update_ics(n, e)).unwrap_or_else(|| ical::to_ics(e))
                    }
                    Item::Todo(t) => now
                        .and_then(|n| update_todo_ics(n, t))
                        .unwrap_or_else(|| ical::todo_to_ics(t)),
                    Item::Card(card) => now
                        .and_then(|n| vcard::update_vcf(n, card))
                        .unwrap_or_else(|| vcard::to_vcf(card)),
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
                    Ok((new, etag)) => {
                        if let (None, Item::Card(vcard::Card { photo: Some(p), .. })) = (id, data)
                            && let vcard::Photo::Data(p) = p
                            && let Err(e) = g.put_photo(&new, p.clone()).await
                        {
                            tracing::warn!("could not upload the picture of a contact: {e}");
                        }
                        Ok(Some((new, etag)))
                    }
                    Err(graph::Error::Conflict) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            }
        }
    }

    /// Pictures of the contacts among these items, by `href`: `None` if they have none. Those that
    /// could not be downloaded are missing.
    async fn photos(
        &self,
        items: &[(String, String, Item, Option<DateTime<Utc>>)],
    ) -> HashMap<String, Option<Vec<u8>>> {
        // Copied: with references in the stream, the compiler cannot tell that it is `Send`.
        let cards: Vec<(String, Option<vcard::Photo>)> = items
            .iter()
            .filter_map(|(href, _, i, _)| match i {
                Item::Card(c) => Some((href.clone(), c.photo.clone())),
                _ => None,
            })
            .collect();
        match self {
            Remote::Dav(client, _) => {
                let read = cards.into_iter().map(|(href, photo)| read_photo(client, href, photo));
                let read: Vec<_> = stream::iter(read).buffer_unordered(6).collect().await;
                read.into_iter().flatten().collect()
            }
            Remote::Graph(g, _) => {
                let ids: Vec<String> = cards.into_iter().map(|(href, _)| href).collect();
                g.photos(&ids).await.unwrap_or_else(|e| {
                    tracing::warn!("could not download the pictures of the contacts: {e}");
                    HashMap::new()
                })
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
            v.into_iter().map(|r| (r.url, r.etag, None, None)).collect::<Vec<_>>()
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
