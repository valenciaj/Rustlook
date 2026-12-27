// SPDX-License-Identifier: GPL-3.0-or-later
//! JMAP client for mail (RFC 8620 and 8621): folders, messages, flags and sending.
//!
//! It is used like the IMAP one, so what JMAP lacks is made up here:
//! - Messages have a text id, the same in every folder; [`Numbers`] gives each one a UID.
//! - The state of the mail is a text without order; [`Numbers`] numbers it, as a `modseq`.
//! - Folders have an id and a parent; their path is built from the names, with `/`.

mod events;
mod http;
mod send;

pub use events::Events;

use crate::imap::{FolderGlance, FolderStatus, RemoteFolder, SystemFlag, role_from_name};
use crate::{Credential, Error, Result, parse};
use futures_util::{StreamExt, TryStreamExt};
use http::Http;
use rustlook_core::{Flags, FolderRole, JmapServer, NewMessage};
use rustlook_i18n::tr;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Level separator in the paths. A folder with it in its name shows a similar character.
const DELIMITER: &str = "/";
/// Messages asked for at once when listing, if the server accepts more.
const MAX_PAGE: usize = 2000;
/// Downloads at the same time. Every server accepts at least four.
const DOWNLOADS: usize = 4;
/// Times a list is started again because the folder changes while it is read.
const LIST_ATTEMPTS: usize = 3;

/// Numbers that stand for the ids and states of an account. They must always be the same, so they
/// are kept in the database.
pub trait Numbers: Send + Sync {
    /// UID of each message id. New ones get increasing numbers, in the order given.
    fn uids(&self, ids: &[String]) -> std::io::Result<Vec<u32>>;
    /// Message ids of these UIDs; unknown ones are left out.
    fn ids(&self, uids: &[u32]) -> std::io::Result<Vec<(u32, String)>>;
    fn state_number(&self, state: &str) -> std::io::Result<u64>;
    fn state(&self, number: u64) -> std::io::Result<Option<String>>;
}

#[derive(Debug, Clone)]
struct Mailbox {
    id: String,
    parent: Option<String>,
    folder: RemoteFolder,
    total: u32,
    unread: u32,
}

/// The folders and the state of the mail at one moment.
#[derive(Debug, Clone)]
struct Snapshot {
    mailboxes: Vec<Mailbox>,
    state: String,
}

/// A message, without its content.
#[derive(Debug, Clone)]
struct Entry {
    id: String,
    mailboxes: HashSet<String>,
    keywords: Vec<String>,
}

pub struct JmapClient {
    http: Http,
    numbers: Arc<dyn Numbers>,
    selected: Option<String>,
    /// Forgotten when something is changed here.
    snapshot: Option<Snapshot>,
    /// Changes since a state. `None`: the server no longer remembers it.
    changes: HashMap<String, Option<Vec<Entry>>>,
    /// Messages the server already had when they were appended.
    kept: HashSet<String>,
    /// As of the last [`changed_folders`](Self::changed_folders).
    watched: Option<Snapshot>,
}

impl JmapClient {
    /// Signs in and reads the session. `insecure_tls` is only for tests.
    pub async fn connect(
        server: &JmapServer,
        credential: &Credential,
        numbers: Arc<dyn Numbers>,
        insecure_tls: bool,
    ) -> Result<Self> {
        Ok(Self {
            http: Http::connect(server, credential, insecure_tls).await?,
            numbers,
            selected: None,
            snapshot: None,
            changes: HashMap::new(),
            kept: HashSet::new(),
            watched: None,
        })
    }

    // ---------- Folders ----------

    async fn read_snapshot(&self) -> Result<Snapshot> {
        let account = &self.http.account;
        let [mailboxes, emails] = self
            .http
            .call([
                ("Mailbox/get", json!({ "accountId": account, "ids": null })),
                // Without ids it only says the state.
                ("Email/get", json!({ "accountId": account, "ids": [], "properties": ["id"] })),
            ])
            .await?;
        Ok(Snapshot {
            mailboxes: read_mailboxes(&mailboxes["list"]),
            state: text(&emails, "state")?,
        })
    }

    async fn snapshot(&mut self) -> Result<&Snapshot> {
        let snapshot = match self.snapshot.take() {
            Some(s) => s,
            None => self.read_snapshot().await?,
        };
        Ok(self.snapshot.insert(snapshot))
    }

    async fn mailbox(&mut self, path: &str) -> Result<Mailbox> {
        let found = self.snapshot().await?.mailboxes.iter().find(|m| m.folder.path == path);
        found.cloned().ok_or_else(|| no_folder(path))
    }

    /// What was known is no longer true.
    fn forget(&mut self) {
        self.snapshot = None;
        self.changes.clear();
    }

    pub async fn list_folders(&mut self) -> Result<Vec<RemoteFolder>> {
        self.forget();
        let folders = self.snapshot().await?.mailboxes.iter().map(|m| m.folder.clone());
        Ok(folders.filter(|f| f.name != crate::imap::DEVICE_SYNC_FOLDER).collect())
    }

    pub fn delimiter(&self) -> String {
        DELIMITER.into()
    }

    pub async fn select(&mut self, path: &str) -> Result<FolderStatus> {
        let glance = self.glance(path).await?;
        self.selected = Some(self.mailbox(path).await?.id);
        Ok(FolderStatus {
            uidvalidity: self.http.validity,
            uidnext: None,
            exists: glance.exists,
            modseq: glance.modseq,
        })
    }

    pub async fn glance(&mut self, path: &str) -> Result<FolderGlance> {
        let m = self.mailbox(path).await?;
        let state = self.snapshot().await?.state.clone();
        let modseq = self.numbers.state_number(&state)?;
        Ok(FolderGlance {
            uidvalidity: Some(self.http.validity),
            uidnext: None,
            exists: m.total,
            unseen: Some(m.unread),
            modseq: Some(modseq),
        })
    }

    pub async fn create_folder(&mut self, path: &str) -> Result<()> {
        let (parent, name) = self.place(path).await?;
        let create = json!({ "new": { "name": name, "parentId": parent, "isSubscribed": true } });
        self.set("Mailbox/set", json!({ "create": create })).await
    }

    pub async fn rename_folder(&mut self, from: &str, to: &str) -> Result<()> {
        let id = self.mailbox(from).await?.id;
        let (parent, name) = self.place(to).await?;
        let update = json!({ id: { "name": name, "parentId": parent } });
        self.set("Mailbox/set", json!({ "update": update })).await
    }

    pub async fn delete_folder(&mut self, path: &str) -> Result<()> {
        let id = self.mailbox(path).await?.id;
        // With messages inside, the server refuses.
        self.set("Mailbox/set", json!({ "destroy": [id], "onDestroyRemoveEmails": false })).await
    }

    pub async fn set_subscribed(&mut self, path: &str, on: bool) -> Result<()> {
        let id = self.mailbox(path).await?.id;
        let update = json!({ id: { "isSubscribed": on } });
        self.set("Mailbox/set", json!({ "update": update })).await
    }

    /// Id of the parent folder and name of a new path.
    async fn place(&mut self, path: &str) -> Result<(Option<String>, String)> {
        let (parent, name) = match path.rsplit_once(DELIMITER) {
            Some((parent, name)) => (Some(self.mailbox(parent).await?.id), name),
            None => (None, path),
        };
        Ok((parent, utf7_imap::decode_utf7_imap(name.to_string())))
    }

    // ---------- Messages ----------

    fn selected(&self) -> Result<&str> {
        self.selected.as_deref().ok_or_else(|| Error::Protocol(tr("no folder is open").into()))
    }

    /// Ids of the messages in the selected folder, the oldest first.
    async fn query(&self) -> Result<Vec<String>> {
        let mut attempt = 1;
        'again: loop {
            let (mut ids, mut state) = (Vec::new(), None);
            loop {
                let [page] = self.http.call([("Email/query", self.page(ids.len())?)]).await?;
                let now = text(&page, "queryState")?;
                if state.get_or_insert_with(|| now.clone()) != &now && attempt < LIST_ATTEMPTS {
                    attempt += 1;
                    continue 'again;
                }
                let new = strings(&page["ids"]);
                if new.is_empty() {
                    return Ok(ids);
                }
                ids.extend(new);
            }
        }
    }

    fn page(&self, position: usize) -> Result<Value> {
        Ok(json!({
            "accountId": self.http.account,
            "filter": { "inMailbox": self.selected()? },
            "sort": [{ "property": "receivedAt", "isAscending": true }],
            "position": position,
            "limit": self.http.max_get.min(MAX_PAGE),
        }))
    }

    async fn entries(&self, ids: &[String]) -> Result<Vec<Entry>> {
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(self.http.max_get.min(MAX_PAGE)) {
            let [r] = self
                .http
                .call([(
                    "Email/get",
                    json!({
                        "accountId": self.http.account,
                        "ids": chunk,
                        "properties": ["id", "mailboxIds", "keywords"],
                    }),
                )])
                .await?;
            out.extend(list(&r["list"]).iter().filter_map(entry));
        }
        Ok(out)
    }

    fn numbered(&self, entries: &[Entry]) -> Result<Vec<(u32, Flags, Vec<String>)>> {
        let ids: Vec<String> = entries.iter().map(|e| e.id.clone()).collect();
        let uids = self.numbers.uids(&ids)?;
        Ok(uids
            .into_iter()
            .zip(entries)
            .map(|(uid, e)| (uid, flags_of(&e.keywords), labels_of(&e.keywords)))
            .collect())
    }

    pub async fn uids_flags_keywords(
        &mut self,
        status: &FolderStatus,
    ) -> Result<Vec<(u32, Flags, Vec<String>)>> {
        if status.exists == 0 {
            return Ok(Vec::new());
        }
        let ids = self.query().await?;
        // Numbered from the oldest to the newest, whatever order the answer comes in.
        self.numbers.uids(&ids)?;
        self.numbered(&self.entries(&ids).await?)
    }

    /// UID and subject of every message in the selected folder.
    pub async fn subjects(&mut self, _: &FolderStatus) -> Result<Vec<(u32, String)>> {
        let ids = self.query().await?;
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(self.http.max_get) {
            let args = json!({
                "accountId": self.http.account,
                "ids": chunk,
                "properties": ["id", "subject"],
            });
            let [r] = self.http.call([("Email/get", args)]).await?;
            let found = list(&r["list"]).iter();
            let (ids, subjects): (Vec<String>, Vec<String>) = found
                .filter_map(|m| Some((m["id"].as_str()?.into(), m["subject"].as_str()?.into())))
                .unzip();
            out.extend(self.numbers.uids(&ids)?.into_iter().zip(subjects));
        }
        Ok(out)
    }

    pub async fn uids(&mut self) -> Result<HashSet<u32>> {
        let ids = self.query().await?;
        Ok(self.numbers.uids(&ids)?.into_iter().collect())
    }

    /// Messages of the selected folder that are new or have changed after `modseq`. It says
    /// nothing about those that left.
    pub async fn changed_since(
        &mut self,
        status: &FolderStatus,
        modseq: u64,
    ) -> Result<Vec<(u32, Flags, Vec<String>)>> {
        let changed = match self.numbers.state(modseq)? {
            Some(state) => {
                if !self.changes.contains_key(&state) {
                    let changed = self.changes_since(&state).await?;
                    self.changes.insert(state.clone(), changed);
                }
                self.changes[&state].as_ref()
            }
            None => None,
        };
        let Some(changed) = changed else { return self.uids_flags_keywords(status).await };
        let selected = self.selected()?;
        let here: Vec<Entry> =
            changed.iter().filter(|e| e.mailboxes.contains(selected)).cloned().collect();
        self.numbered(&here)
    }

    /// Messages of any folder that are new or have changed. `None` if the server does not
    /// remember that state.
    async fn changes_since(&self, state: &str) -> Result<Option<Vec<Entry>>> {
        let (mut since, mut ids, mut seen) = (state.to_string(), Vec::new(), HashSet::new());
        loop {
            let args = json!({ "accountId": self.http.account, "sinceState": since });
            let r = match self.http.call([("Email/changes", args)]).await {
                Ok([r]) => r,
                Err(Error::Jmap { kind, .. }) if kind == "cannotCalculateChanges" => {
                    return Ok(None);
                }
                Err(e) => return Err(e),
            };
            for id in strings(&r["created"]).into_iter().chain(strings(&r["updated"])) {
                if seen.insert(id.clone()) {
                    ids.push(id);
                }
            }
            let next = text(&r, "newState")?;
            if r["hasMoreChanges"] != true || next == since {
                break;
            }
            since = next;
        }
        Ok(Some(self.entries(&ids).await?))
    }

    /// Downloads full messages by UID. Those no longer there are left out.
    pub async fn fetch_messages(&mut self, uids: &[u32]) -> Result<Vec<NewMessage>> {
        let known = self.numbers.ids(uids)?;
        let mut out = Vec::with_capacity(known.len());
        for chunk in known.chunks(self.http.max_get) {
            let ids: Vec<&str> = chunk.iter().map(|(_, id)| id.as_str()).collect();
            let args = json!({
                "accountId": self.http.account,
                "ids": ids,
                "properties": ["id", "blobId", "keywords", "size", "receivedAt"],
            });
            let [r] = self.http.call([("Email/get", args)]).await?;
            let uid_of: HashMap<&str, u32> =
                chunk.iter().map(|(uid, id)| (id.as_str(), *uid)).collect();
            let http = &self.http;
            let downloads = list(&r["list"]).iter().filter_map(|m| {
                let uid = *uid_of.get(m["id"].as_str()?)?;
                let blob = m["blobId"].as_str()?;
                Some(async move {
                    let raw = http.download(blob).await?;
                    Ok::<_, Error>(raw.map(|raw| read_message(uid, m, &raw)))
                })
            });
            // Collected first: a stream over the borrowed iterator would not be `Send`.
            let downloads: Vec<_> = downloads.collect();
            let messages: Vec<Option<NewMessage>> =
                futures_util::stream::iter(downloads).buffered(DOWNLOADS).try_collect().await?;
            out.extend(messages.into_iter().flatten());
        }
        Ok(out)
    }

    /// Messages of the selected folder with that Message-ID.
    pub async fn find_by_message_id(&mut self, message_id: &str) -> Result<Vec<u32>> {
        let wanted = message_id.trim().trim_matches(['<', '>']);
        let filter = json!({
            "operator": "AND",
            "conditions": [
                { "inMailbox": self.selected()? },
                { "header": ["Message-ID", wanted] },
            ],
        });
        let args = json!({ "accountId": self.http.account, "filter": filter });
        let candidates = match self.http.call([("Email/query", args)]).await {
            Ok([r]) => strings(&r["ids"]),
            // Not every server searches headers. It is used on Drafts, which is small.
            Err(Error::Jmap { kind, .. }) if kind == "unsupportedFilter" => self.query().await?,
            Err(e) => return Err(e),
        };
        let mut found = Vec::new();
        for chunk in candidates.chunks(self.http.max_get) {
            let args = json!({
                "accountId": self.http.account,
                "ids": chunk,
                "properties": ["id", "messageId"],
            });
            let [r] = self.http.call([("Email/get", args)]).await?;
            // The filter also finds those that only contain it.
            found.extend(
                list(&r["list"])
                    .iter()
                    .filter(|m| strings(&m["messageId"]).iter().any(|id| id == wanted))
                    .filter_map(|m| m["id"].as_str().map(str::to_string)),
            );
        }
        Ok(self.numbers.uids(&found)?)
    }

    // ---------- Changes ----------

    /// A `Foo/set`. Fails if any of the changes was refused; what is no longer there is not an
    /// error.
    async fn set(&mut self, method: &str, mut args: Value) -> Result<()> {
        args["accountId"] = json!(self.http.account);
        self.forget();
        let [r] = self.http.call([(method, args)]).await?;
        for refused in ["notCreated", "notUpdated", "notDestroyed"] {
            for e in r[refused].as_object().into_iter().flat_map(Map::values) {
                if e["type"] != "notFound" {
                    return Err(refusal(e));
                }
            }
        }
        Ok(())
    }

    /// The same change to several messages.
    async fn patch(&mut self, uids: &[u32], patch: Map<String, Value>) -> Result<()> {
        if patch.is_empty() {
            return Ok(());
        }
        let ids = self.numbers.ids(uids)?;
        for chunk in ids.chunks(self.http.max_set) {
            let update: Map<String, Value> =
                chunk.iter().map(|(_, id)| (id.clone(), Value::Object(patch.clone()))).collect();
            self.set("Email/set", json!({ "update": update })).await?;
        }
        Ok(())
    }

    pub async fn store_keywords(
        &mut self,
        uids: &[u32],
        add: &[&str],
        remove: &[&str],
    ) -> Result<()> {
        let mut changes = Map::new();
        for (list, value) in [(remove, Value::Null), (add, Value::Bool(true))] {
            for k in list.iter().filter(|k| rustlook_core::is_keyword(k)) {
                changes.insert(keyword_path(&k.to_lowercase()), value.clone());
            }
        }
        self.patch(uids, changes).await
    }

    pub async fn store_flags(&mut self, uid: u32, flags: Flags) -> Result<()> {
        let all = [
            ("$seen", flags.seen),
            ("$flagged", flags.flagged),
            ("$answered", flags.answered),
            ("$draft", flags.draft),
        ];
        self.patch(&[uid], all.into_iter().map(|(k, on)| keyword_change(k, on)).collect()).await
    }

    pub async fn change_flags(&mut self, uid: u32, before: Flags, now: Flags) -> Result<()> {
        let all = [
            ("$seen", before.seen, now.seen),
            ("$flagged", before.flagged, now.flagged),
            ("$answered", before.answered, now.answered),
            ("$draft", before.draft, now.draft),
        ];
        let differ = all.into_iter().filter(|(_, b, n)| b != n);
        self.patch(&[uid], differ.map(|(k, _, on)| keyword_change(k, on)).collect()).await
    }

    pub async fn store_flag(&mut self, uids: &[u32], flag: SystemFlag, on: bool) -> Result<()> {
        let keyword = match flag {
            SystemFlag::Seen => "$seen",
            SystemFlag::Flagged => "$flagged",
        };
        self.patch(uids, [keyword_change(keyword, on)].into_iter().collect()).await
    }

    pub async fn move_messages(&mut self, uids: &[u32], target: &str) -> Result<()> {
        let target = self.mailbox(target).await?.id;
        let from = self.selected()?.to_string();
        if from == target {
            return Ok(());
        }
        let mut changes = Map::new();
        changes.insert(mailbox_path(&from), Value::Null);
        changes.insert(mailbox_path(&target), Value::Bool(true));
        self.patch(uids, changes).await
    }

    /// Deletes messages from the selected folder. Those that are also in another one stay there.
    pub async fn delete_messages(&mut self, uids: &[u32]) -> Result<()> {
        let ids: Vec<String> = self
            .numbers
            .ids(uids)?
            .into_iter()
            .map(|(_, id)| id)
            .filter(|id| !self.kept.contains(id))
            .collect();
        let from = self.selected()?.to_string();
        for chunk in ids.chunks(self.http.max_set) {
            let (mut destroy, mut update) = (Vec::new(), Map::new());
            for e in self.entries(chunk).await? {
                if !e.mailboxes.contains(&from) {
                    continue;
                }
                if e.mailboxes.len() > 1 {
                    update.insert(e.id, json!({ mailbox_path(&from): null }));
                } else {
                    destroy.push(e.id);
                }
            }
            if !destroy.is_empty() || !update.is_empty() {
                self.set("Email/set", json!({ "destroy": destroy, "update": update })).await?;
            }
        }
        Ok(())
    }

    /// Adds a message to a folder. `flags` as in IMAP: `(\Seen $label1)`.
    pub async fn append(
        &mut self,
        path: &str,
        flags: Option<&str>,
        date: Option<chrono::DateTime<chrono::FixedOffset>>,
        raw: &[u8],
    ) -> Result<()> {
        let mailbox = self.mailbox(path).await?.id;
        let keywords: Map<String, Value> = flags
            .unwrap_or_default()
            .trim_matches(['(', ')'])
            .split_whitespace()
            .map(|f| (f.replacen('\\', "$", 1).to_lowercase(), Value::Bool(true)))
            .collect();
        let (id, existed) = self.import(&mailbox, keywords, date, raw).await?;
        if existed {
            self.kept.insert(id);
        }
        Ok(())
    }

    /// Uploads a message and returns its id and whether the server already had it.
    async fn import(
        &mut self,
        mailbox: &str,
        keywords: Map<String, Value>,
        date: Option<chrono::DateTime<chrono::FixedOffset>>,
        raw: &[u8],
    ) -> Result<(String, bool)> {
        let blob = self.http.upload(raw).await?;
        self.forget();
        let mut email = json!({
            "blobId": blob,
            "mailboxIds": { mailbox: true },
            "keywords": keywords,
        });
        if let Some(d) = date {
            email["receivedAt"] = json!(d.to_utc().format("%Y-%m-%dT%H:%M:%SZ").to_string());
        }
        let args = json!({ "accountId": self.http.account, "emails": { "new": email } });
        let [r] = self.http.call([("Email/import", args)]).await?;
        if let Some(id) = r["created"]["new"]["id"].as_str() {
            return Ok((id.to_string(), false));
        }
        let e = &r["notCreated"]["new"];
        match (e["type"].as_str(), e["existingId"].as_str()) {
            // The very same message is somewhere else: it is put in this folder too.
            (Some("alreadyExists"), Some(id)) => {
                let update = json!({ id: { mailbox_path(mailbox): true } });
                self.set("Email/set", json!({ "update": update })).await?;
                Ok((id.to_string(), true))
            }
            _ => Err(refusal(e)),
        }
    }

    // ---------- Watching ----------

    /// Opens the channel through which the server tells that something has changed.
    pub async fn events(&self) -> Result<Events> {
        self.http.events().await
    }

    /// Paths of the folders that have changed since the last time it was asked (none the first
    /// time). `None`: any of them.
    pub async fn changed_folders(&mut self) -> Result<Option<Vec<String>>> {
        let now = self.read_snapshot().await?;
        let Some(before) = self.watched.replace(now.clone()) else { return Ok(Some(Vec::new())) };
        let places = |s: &Snapshot| -> Vec<(String, String)> {
            let mut all: Vec<_> =
                s.mailboxes.iter().map(|m| (m.id.clone(), m.folder.path.clone())).collect();
            all.sort();
            all
        };
        if places(&before) != places(&now) {
            return Ok(None);
        }
        if before.state == now.state {
            return Ok(Some(Vec::new()));
        }
        let Some(changed) = self.changes_since(&before.state).await? else { return Ok(None) };
        let touched: HashSet<&String> = changed.iter().flat_map(|e| &e.mailboxes).collect();
        let counts: HashMap<&str, (u32, u32)> =
            before.mailboxes.iter().map(|m| (m.id.as_str(), (m.total, m.unread))).collect();
        Ok(Some(
            now.mailboxes
                .iter()
                .filter(|m| m.folder.selectable)
                // Messages that left a folder only show in its totals.
                .filter(|m| {
                    touched.contains(&m.id)
                        || counts.get(m.id.as_str()) != Some(&(m.total, m.unread))
                })
                .map(|m| m.folder.path.clone())
                .collect(),
        ))
    }
}

fn no_folder(path: &str) -> Error {
    Error::Jmap {
        kind: "notFound".into(),
        detail: rustlook_i18n::trf!(
            "there is no folder {}",
            utf7_imap::decode_utf7_imap(path.to_string())
        ),
    }
}

/// A `SetError` (RFC 8620, 5.3).
fn refusal(e: &Value) -> Error {
    let kind = e["type"].as_str().unwrap_or("serverFail").to_string();
    let detail = e["description"].as_str().unwrap_or(&kind).to_string();
    Error::Jmap { kind, detail }
}

fn text(v: &Value, name: &str) -> Result<String> {
    v[name].as_str().map(str::to_string).ok_or_else(|| Error::Protocol(format!("JMAP: {name}")))
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn strings(v: &Value) -> Vec<String> {
    list(v).iter().filter_map(|x| x.as_str().map(str::to_string)).collect()
}

/// Keys whose value is `true`, as in `keywords` and `mailboxIds`.
fn set_of(v: &Value) -> impl Iterator<Item = String> + '_ {
    v.as_object().into_iter().flatten().filter(|(_, on)| **on == true).map(|(k, _)| k.clone())
}

fn entry(v: &Value) -> Option<Entry> {
    Some(Entry {
        id: v["id"].as_str()?.to_string(),
        mailboxes: set_of(&v["mailboxIds"]).collect(),
        keywords: set_of(&v["keywords"]).collect(),
    })
}

fn read_message(uid: u32, v: &Value, raw: &[u8]) -> NewMessage {
    let keywords: Vec<String> = set_of(&v["keywords"]).collect();
    let received = v["receivedAt"]
        .as_str()
        .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
        .map(|d| d.to_utc());
    let size = v["size"].as_i64().unwrap_or(raw.len() as i64);
    let mut m = parse::parse_message(uid, flags_of(&keywords), size, received, raw);
    m.keywords = labels_of(&keywords);
    m
}

fn flags_of(keywords: &[String]) -> Flags {
    let has = |k: &str| keywords.iter().any(|x| x.eq_ignore_ascii_case(k));
    Flags {
        seen: has("$seen"),
        flagged: has("$flagged"),
        answered: has("$answered"),
        draft: has("$draft"),
    }
}

/// Keywords that are not a system flag.
fn labels_of(keywords: &[String]) -> Vec<String> {
    let system = ["$seen", "$flagged", "$answered", "$draft"];
    keywords
        .iter()
        .filter(|k| !system.iter().any(|s| k.eq_ignore_ascii_case(s)))
        .filter(|k| rustlook_core::is_keyword(k))
        .cloned()
        .collect()
}

/// Escapes a key inside the path of a change (RFC 6901).
fn escaped(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn keyword_path(keyword: &str) -> String {
    format!("keywords/{}", escaped(keyword))
}

fn mailbox_path(id: &str) -> String {
    format!("mailboxIds/{}", escaped(id))
}

fn keyword_change(keyword: &str, on: bool) -> (String, Value) {
    (keyword_path(keyword), if on { Value::Bool(true) } else { Value::Null })
}

fn read_mailboxes(v: &Value) -> Vec<Mailbox> {
    let count = |m: &Value, k: &str| m[k].as_u64().unwrap_or(0).try_into().unwrap_or(u32::MAX);
    let mut all: Vec<Mailbox> = list(v)
        .iter()
        .filter_map(|m| {
            let name = m["name"].as_str().unwrap_or_default().to_string();
            Some(Mailbox {
                id: m["id"].as_str()?.to_string(),
                parent: m["parentId"].as_str().map(str::to_string),
                folder: RemoteFolder {
                    path: String::new(),
                    name,
                    role: m["role"].as_str().and_then(role),
                    selectable: m["myRights"]["mayReadItems"] != false,
                },
                total: count(m, "totalEmails"),
                unread: count(m, "unreadEmails"),
            })
        })
        .collect();
    // By name, only the roles the server does not give and only at the first level.
    for i in 0..all.len() {
        if all[i].folder.role.is_none() && all[i].parent.is_none() {
            let role = role_from_name(&all[i].folder.name);
            if role.is_some() && !all.iter().any(|m| m.folder.role == role) {
                all[i].folder.role = role;
            }
        }
    }
    let mut taken = HashSet::new();
    let paths: Vec<String> = all
        .iter()
        .map(|m| {
            let path = path_of(&all, m);
            // Two names may look the same once the separator is replaced.
            if taken.insert(path.clone()) { path } else { format!("{path} ({})", m.id) }
        })
        .collect();
    for (m, path) in all.iter_mut().zip(paths) {
        m.folder.path = path;
    }
    all.sort_by(|a, b| a.folder.path.cmp(&b.folder.path));
    all
}

/// Path like the IMAP ones: the inbox is always `INBOX` and names go in modified UTF-7.
fn path_of(all: &[Mailbox], mailbox: &Mailbox) -> String {
    let (mut parts, mut current) = (Vec::new(), Some(mailbox));
    while let Some(m) = current {
        if m.folder.role == Some(FolderRole::Inbox) {
            parts.push("INBOX".to_string());
            break;
        }
        let name = m.folder.name.replace(DELIMITER, "\u{2215}");
        parts.push(utf7_imap::encode_utf7_imap(name));
        // A folder cannot be deeper than the number of folders: that would be a loop.
        current = m
            .parent
            .as_ref()
            .filter(|_| parts.len() < all.len())
            .and_then(|p| all.iter().find(|m| m.id == *p));
    }
    parts.reverse();
    parts.join(DELIMITER)
}

fn role(name: &str) -> Option<FolderRole> {
    Some(match name.to_ascii_lowercase().as_str() {
        "inbox" => FolderRole::Inbox,
        "sent" => FolderRole::Sent,
        "drafts" => FolderRole::Drafts,
        "trash" => FolderRole::Trash,
        "junk" => FolderRole::Junk,
        "archive" => FolderRole::Archive,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
