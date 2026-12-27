// SPDX-License-Identifier: GPL-3.0-or-later
//! A JMAP server in memory (RFC 8620 and 8621) with just what Rustlook uses. It gives short pages,
//! so that they have to be asked for one by one, and forbids two equal messages, as the standard
//! allows.

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

pub const TOKEN: &str = "token-valido";
const PAGE: usize = 3;
const CORE: &str = "urn:ietf:params:jmap:core";
const MAIL: &str = "urn:ietf:params:jmap:mail";
const SUBMISSION: &str = "urn:ietf:params:jmap:submission";

#[derive(Clone, PartialEq)]
pub struct Email {
    pub mailboxes: Vec<String>,
    pub keywords: Vec<String>,
    pub received: String,
    pub raw: Vec<u8>,
}

pub struct Db {
    pub emails: BTreeMap<String, Email>,
    pub mailboxes: BTreeMap<String, Value>,
    /// Each change: (id, what). The state is how many there have been.
    log: Vec<(String, &'static str)>,
    /// States before this one are forgotten.
    pub forgotten: usize,
    blobs: BTreeMap<String, Vec<u8>>,
    n: usize,
    /// (from, recipients, message)
    pub sent: Vec<(String, Vec<String>, Vec<u8>)>,
    /// Without it, searching a header is an error.
    pub searches_headers: bool,
    /// Methods called, in order.
    pub calls: Vec<String>,
}

#[derive(Clone)]
pub struct Fake {
    pub db: Arc<Mutex<Db>>,
    notices: broadcast::Sender<()>,
    pub url: String,
}

fn mailbox(name: &str, role: Option<&str>) -> Value {
    json!({ "name": name, "parentId": null, "role": role, "isSubscribed": true })
}

impl Fake {
    pub async fn start() -> Self {
        let mailboxes = [
            ("m-in", mailbox("Inbox", Some("inbox"))),
            ("m-sent", mailbox("Sent", Some("sent"))),
            ("m-drafts", mailbox("Drafts", Some("drafts"))),
            ("m-trash", mailbox("Trash", Some("trash"))),
            ("m-junk", mailbox("Junk", Some("junk"))),
        ];
        let db = Db {
            emails: BTreeMap::new(),
            mailboxes: mailboxes.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            log: Vec::new(),
            forgotten: 0,
            blobs: BTreeMap::new(),
            n: 0,
            sent: Vec::new(),
            searches_headers: true,
            calls: Vec::new(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Self {
            db: Arc::new(Mutex::new(db)),
            notices: broadcast::channel(16).0,
            url: format!("http://{}", listener.local_addr().unwrap()),
        };
        let app = Router::new()
            .route("/.well-known/jmap", get(|| async { Redirect::temporary("/session") }))
            .route("/session", get(session))
            .route("/api", post(api))
            .route("/upload/{account}/", post(upload))
            .route("/download/{account}/{blob}/{name}", get(download))
            .route("/events", get(events))
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        fake
    }

    pub fn db(&self) -> std::sync::MutexGuard<'_, Db> {
        self.db.lock().unwrap()
    }

    /// Something done from another program.
    pub fn change<T>(&self, f: impl FnOnce(&mut Db) -> T) -> T {
        let r = f(&mut self.db());
        let _ = self.notices.send(());
        r
    }
}

impl Db {
    fn state(&self) -> String {
        format!("s{}", self.log.len())
    }

    fn new_id(&mut self, prefix: &str) -> String {
        self.n += 1;
        format!("{prefix}{}", self.n)
    }

    pub fn deliver(&mut self, mailbox: &str, minute: u32, raw: &str) -> String {
        let id = self.new_id("e");
        let email = Email {
            mailboxes: vec![mailbox.into()],
            keywords: vec![],
            received: format!("2026-12-01T10:{minute:02}:00Z"),
            raw: raw.as_bytes().to_vec(),
        };
        self.emails.insert(id.clone(), email);
        self.log.push((id.clone(), "created"));
        id
    }

    pub fn edit(&mut self, id: &str, f: impl FnOnce(&mut Email)) {
        f(self.emails.get_mut(id).unwrap());
        self.log.push((id.into(), "updated"));
    }

    pub fn destroy(&mut self, id: &str) {
        self.emails.remove(id).unwrap();
        self.log.push((id.into(), "destroyed"));
    }

    fn sorted(&self) -> Vec<(&String, &Email)> {
        let mut all: Vec<_> = self.emails.iter().collect();
        all.sort_by(|a, b| a.1.received.cmp(&b.1.received).then(a.0.cmp(b.0)));
        all
    }

    /// Applies the changes to a message, or says why not.
    fn patch(&mut self, id: &str, patch: &Map<String, Value>) -> Result<(), Value> {
        let Some(mut e) = self.emails.get(id).cloned() else {
            return Err(json!({ "type": "notFound" }));
        };
        for (path, value) in patch {
            let (list, key) = match path.split_once('/') {
                Some(("keywords", k)) => (&mut e.keywords, k),
                Some(("mailboxIds", k)) => (&mut e.mailboxes, k),
                _ => return Err(json!({ "type": "invalidPatch" })),
            };
            let key = key.replace("~1", "/").replace("~0", "~");
            list.retain(|x| *x != key);
            if *value == true {
                list.push(key);
            } else if !value.is_null() {
                return Err(json!({ "type": "invalidProperties" }));
            }
        }
        if e.mailboxes.is_empty() || e.mailboxes.iter().any(|m| !self.mailboxes.contains_key(m)) {
            return Err(json!({ "type": "invalidProperties", "description": "mailboxIds" }));
        }
        if self.emails[id] != e {
            self.edit(id, |old| *old = e);
        }
        Ok(())
    }

    fn email_set(&mut self, args: &Value) -> Value {
        let (mut updated, mut not_updated) = (Map::new(), Map::new());
        let (mut destroyed, mut not_destroyed) = (Vec::new(), Map::new());
        for (id, patch) in args["update"].as_object().into_iter().flatten() {
            match self.patch(id, patch.as_object().unwrap()) {
                Ok(()) => updated.insert(id.clone(), Value::Null),
                Err(e) => not_updated.insert(id.clone(), e),
            };
        }
        for id in args["destroy"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if self.emails.contains_key(id) {
                self.destroy(id);
                destroyed.push(id);
            } else {
                not_destroyed.insert(id.into(), json!({ "type": "notFound" }));
            }
        }
        json!({ "updated": updated, "notUpdated": not_updated, "destroyed": destroyed,
            "notDestroyed": not_destroyed, "newState": self.state() })
    }

    fn mailbox_set(&mut self, args: &Value) -> Value {
        let (mut created, mut refused) = (Map::new(), Map::new());
        for (key, new) in args["create"].as_object().into_iter().flatten() {
            let id = self.new_id("m");
            let mut m = mailbox("", None);
            m.as_object_mut().unwrap().extend(new.as_object().unwrap().clone());
            self.mailboxes.insert(id.clone(), m);
            created.insert(key.clone(), json!({ "id": id }));
        }
        for (id, patch) in args["update"].as_object().into_iter().flatten() {
            let m = self.mailboxes.get_mut(id).unwrap().as_object_mut().unwrap();
            m.extend(patch.as_object().unwrap().clone());
        }
        for id in args["destroy"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if self.mailboxes.values().any(|m| m["parentId"] == id) {
                refused.insert(id.into(), json!({ "type": "mailboxHasChild" }));
            } else if self.emails.values().any(|e| e.mailboxes.iter().any(|m| m == id)) {
                refused.insert(id.into(), json!({ "type": "mailboxHasEmail" }));
            } else {
                self.mailboxes.remove(id);
            }
        }
        json!({ "created": created, "notDestroyed": refused })
    }

    fn import(&mut self, args: &Value) -> Value {
        let new = &args["emails"]["new"];
        let raw = self.blobs[new["blobId"].as_str().unwrap()].clone();
        if let Some((id, _)) = self.emails.iter().find(|(_, e)| e.raw == raw) {
            let e = json!({ "type": "alreadyExists", "existingId": id });
            return json!({ "created": null, "notCreated": { "new": e } });
        }
        let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        let id = self.new_id("e");
        let email = Email {
            mailboxes: keys(&new["mailboxIds"]),
            keywords: keys(&new["keywords"]),
            received: new["receivedAt"].as_str().unwrap_or("2026-12-02T00:00:00Z").into(),
            raw,
        };
        self.emails.insert(id.clone(), email);
        self.log.push((id.clone(), "created"));
        json!({ "created": { "new": { "id": id } } })
    }

    /// The answer to the submission and, if it was sent, that of the change it asks for.
    fn submit(&mut self, args: &Value) -> Vec<(&'static str, Value)> {
        let s = &args["create"]["send"];
        let to: Vec<String> = s["envelope"]["rcptTo"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["email"].as_str().unwrap().to_string())
            .collect();
        if to.iter().any(|t| t.starts_with("nadie@")) {
            let e = json!({ "type": "invalidRecipients", "description": "no such recipient" });
            return vec![("EmailSubmission/set", json!({ "notCreated": { "send": e } }))];
        }
        assert_eq!(s["identityId"], "i-ana");
        let id = s["emailId"].as_str().unwrap();
        let from = s["envelope"]["mailFrom"]["email"].as_str().unwrap().to_string();
        let raw = self.emails[id].raw.clone();
        self.sent.push((from, to, raw));
        let mut then = json!({ "accountId": "a1" });
        if let Some(patch) = args["onSuccessUpdateEmail"].get("#send") {
            then["update"] = json!({ id: patch });
        }
        if args["onSuccessDestroyEmail"][0] == "#send" {
            then["destroy"] = json!([id]);
        }
        let then = self.email_set(&then);
        vec![
            ("EmailSubmission/set", json!({ "created": { "send": { "id": "s1" } } })),
            ("Email/set", then),
        ]
    }

    fn email_get(&self, args: &Value) -> Value {
        let list: Vec<Value> = args["ids"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|id| {
                let id = id.as_str()?;
                let e = self.emails.get(id)?;
                let set = |l: &[String]| -> Map<String, Value> {
                    l.iter().map(|k| (k.clone(), true.into())).collect()
                };
                let raw = String::from_utf8_lossy(&e.raw);
                let subject = raw.lines().find_map(|l| l.strip_prefix("Subject: "));
                Some(json!({
                    "id": id, "subject": subject, "blobId": format!("b-{id}"), "size": e.raw.len(),
                    "receivedAt": e.received, "messageId": [message_id(&e.raw)],
                    "mailboxIds": set(&e.mailboxes), "keywords": set(&e.keywords),
                }))
            })
            // In any order, as the standard allows.
            .rev()
            .collect();
        json!({ "state": self.state(), "list": list, "notFound": [] })
    }

    fn query(&self, args: &Value) -> Value {
        let filter = &args["filter"];
        let empty = Vec::new();
        let conditions = filter["conditions"].as_array().unwrap_or(&empty);
        let all: Vec<&Value> = std::iter::once(filter).chain(conditions).collect();
        let mailbox = all.iter().find_map(|c| c["inMailbox"].as_str()).unwrap();
        let header = all.iter().find_map(|c| c["header"][1].as_str());
        let from = args["position"].as_u64().unwrap_or(0) as usize;
        let ids: Vec<&String> = self
            .sorted()
            .into_iter()
            .filter(|(_, e)| e.mailboxes.iter().any(|m| m == mailbox))
            .filter(|(_, e)| header.is_none_or(|h| message_id(&e.raw).contains(h)))
            .map(|(id, _)| id)
            .skip(from)
            .take(PAGE)
            .collect();
        json!({ "ids": ids, "queryState": self.state(), "position": from })
    }

    fn mailbox_get(&self) -> Value {
        let list: Vec<Value> = self
            .mailboxes
            .iter()
            .map(|(id, m)| {
                let inside = || self.emails.values().filter(|e| e.mailboxes.contains(id));
                let mut m = m.clone();
                m["id"] = json!(id);
                m["totalEmails"] = json!(inside().count());
                m["unreadEmails"] =
                    json!(inside().filter(|e| !e.keywords.contains(&"$seen".into())).count());
                m["myRights"] = json!({ "mayReadItems": true });
                m
            })
            .collect();
        json!({ "state": "m", "list": list })
    }

    fn changes(&self, args: &Value) -> Result<Value, Value> {
        let since: usize = args["sinceState"].as_str().unwrap()[1..].parse().unwrap();
        if since < self.forgotten {
            return Err(json!({ "type": "cannotCalculateChanges" }));
        }
        let to = (since + PAGE).min(self.log.len());
        let of = |what: &str| -> Vec<&String> {
            self.log[since..to].iter().filter(|(_, w)| *w == what).map(|(id, _)| id).collect()
        };
        Ok(json!({
            "newState": format!("s{to}"), "hasMoreChanges": to < self.log.len(),
            "created": of("created"), "updated": of("updated"), "destroyed": of("destroyed"),
        }))
    }
}

fn message_id(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let line = text.lines().find_map(|l| l.strip_prefix("Message-ID: ")).unwrap_or_default();
    line.trim_matches(['<', '>']).to_string()
}

fn authorized(h: &HeaderMap) -> bool {
    // ana@example.com:secreto
    let valid =
        ["Basic YW5hQGV4YW1wbGUuY29tOnNlY3JldG8=", &format!("Bearer {TOKEN}")].map(str::to_string);
    let sent = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default();
    valid.iter().any(|v| v == sent)
}

async fn session(h: HeaderMap) -> Response {
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(json!({
        "capabilities": { CORE: { "maxObjectsInGet": 4, "maxObjectsInSet": 2, "maxSizeUpload": 100_000 } },
        "accounts": { "a1": { "accountCapabilities": { MAIL: {}, SUBMISSION: {} } } },
        "primaryAccounts": { MAIL: "a1", SUBMISSION: "a1" },
        "apiUrl": "/api",
        "uploadUrl": "/upload/{accountId}/",
        "downloadUrl": "/download/{accountId}/{blobId}/{name}?type={type}",
        "eventSourceUrl": "/events?types={types}&closeafter={closeafter}&ping={ping}",
        "state": "0",
    }))
    .into_response()
}

async fn upload(State(f): State<Fake>, h: HeaderMap, body: Bytes) -> Response {
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut db = f.db();
    let id = db.new_id("up");
    db.blobs.insert(id.clone(), body.to_vec());
    Json(json!({ "accountId": "a1", "blobId": id, "size": body.len() })).into_response()
}

async fn download(
    State(f): State<Fake>,
    h: HeaderMap,
    Path((_, blob, _)): Path<(String, String, String)>,
) -> Response {
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match f.db().emails.get(blob.trim_start_matches("b-")) {
        Some(e) => e.raw.clone().into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn events(State(f): State<Fake>, h: HeaderMap) -> Response {
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let hello = futures_util::stream::iter([Ok::<_, std::convert::Infallible>(": hello\n\n")]);
    let notices = futures_util::stream::unfold(f.notices.subscribe(), |mut rx| async {
        rx.recv().await.ok()?;
        let notice = "event: state\ndata: {\"@type\":\"StateChange\",\"changed\":{}}\n\n";
        Some((Ok(notice), rx))
    });
    let body = Body::from_stream(futures_util::StreamExt::chain(hello, notices));
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

async fn api(State(f): State<Fake>, h: HeaderMap, Json(body): Json<Value>) -> Response {
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut out: Vec<Value> = Vec::new();
    let mut db = f.db();
    let before = db.log.len();
    for call in body["methodCalls"].as_array().unwrap() {
        let (method, args, id) = (call[0].as_str().unwrap(), &call[1], &call[2]);
        assert_eq!(args["accountId"], "a1", "{method}");
        db.calls.push(method.into());
        let answers = match method {
            "Mailbox/get" => vec![("Mailbox/get", db.mailbox_get())],
            "Mailbox/set" => vec![("Mailbox/set", db.mailbox_set(args))],
            "Email/get" => {
                assert!(args["ids"].as_array().unwrap().len() <= 4, "maxObjectsInGet");
                vec![("Email/get", db.email_get(args))]
            }
            "Email/query" if !db.searches_headers && args["filter"]["conditions"].is_array() => {
                vec![("error", json!({ "type": "unsupportedFilter" }))]
            }
            "Email/query" => vec![("Email/query", db.query(args))],
            "Email/changes" => vec![match db.changes(args) {
                Ok(v) => ("Email/changes", v),
                Err(e) => ("error", e),
            }],
            "Email/set" => vec![("Email/set", db.email_set(args))],
            "Email/import" => vec![("Email/import", db.import(args))],
            "Identity/get" => {
                vec![(
                    "Identity/get",
                    json!({ "list": [{ "id": "i-ana", "email": "ana@example.com" }] }),
                )]
            }
            "EmailSubmission/set" => db.submit(args),
            other => panic!("unexpected method: {other}"),
        };
        out.extend(answers.into_iter().map(|(name, args)| json!([name, args, id])));
    }
    let changed = db.log.len() != before;
    drop(db);
    if changed {
        let _ = f.notices.send(());
    }
    Json(json!({ "methodResponses": out, "sessionState": "0" })).into_response()
}
