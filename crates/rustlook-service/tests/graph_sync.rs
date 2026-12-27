// SPDX-License-Identifier: GPL-3.0-or-later
//! Microsoft 365 calendar and contacts against a fake in-memory Graph.

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Form, Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::{Duration, TimeZone, Utc};
use rustlook_core::{AuthMethod, NewAccount, NewEvent, OAuthProvider, Security, ServerConfig};
use rustlook_oauth::{Client, Tokens};
use rustlook_secrets::MemorySecrets;
use rustlook_service::cloud::CloudEndpoints;
use rustlook_service::{Error, Service};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Db {
    events: BTreeMap<String, Value>,
    contacts: BTreeMap<String, Value>,
    photos: HashMap<String, Vec<u8>>,
    n: u64,
}
type St = Arc<Mutex<Db>>;

fn authed(h: &HeaderMap) -> bool {
    h.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer graph-1")
}

fn bump(db: &mut Db, v: &mut Value) {
    db.n += 1;
    v["@odata.etag"] = json!(format!("W/\"{}\"", db.n));
}

fn if_match(h: &HeaderMap, cur: &Value) -> bool {
    match h.get("if-match").and_then(|v| v.to_str().ok()) {
        Some(e) => cur["@odata.etag"].as_str() == Some(e),
        None => true,
    }
}

fn table<'a>(db: &'a mut Db, what: &str) -> &'a mut BTreeMap<String, Value> {
    if what == "events" { &mut db.events } else { &mut db.contacts }
}

async fn create(st: St, h: HeaderMap, what: &str, mut body: Value) -> Response {
    if !authed(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut db = st.lock().unwrap();
    let id = format!("{what}-{}", db.n + 1);
    body["id"] = json!(id);
    if what == "events" {
        body["iCalUId"] = json!(format!("ical-{id}"));
        body["type"] =
            json!(if body["recurrence"].is_null() { "singleInstance" } else { "seriesMaster" });
    }
    bump(&mut db, &mut body);
    table(&mut db, what).insert(id, body.clone());
    (StatusCode::CREATED, Json(body)).into_response()
}

async fn one(st: St, h: HeaderMap, what: &str, id: String) -> Response {
    if !authed(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match table(&mut st.lock().unwrap(), what).get(&id) {
        Some(v) => Json(v.clone()).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn change(st: St, h: HeaderMap, what: &str, id: String, body: Option<Value>) -> Response {
    if !authed(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut db = st.lock().unwrap();
    let Some(cur) = table(&mut db, what).get(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !if_match(&h, &cur) {
        return StatusCode::PRECONDITION_FAILED.into_response();
    }
    match body {
        None => {
            table(&mut db, what).remove(&id);
            StatusCode::NO_CONTENT.into_response()
        }
        Some(b) => {
            let mut new = cur;
            for (k, v) in b.as_object().unwrap() {
                new[k] = v.clone();
            }
            bump(&mut db, &mut new);
            table(&mut db, what).insert(id, new.clone());
            Json(new).into_response()
        }
    }
}

async fn fake_graph(st: St) -> String {
    let list = |what: &'static str| {
        move |State(st): State<St>, h: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
            if !authed(&h) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let mut db = st.lock().unwrap();
            // As Graph does, only what was asked for (and always the etag).
            let fields: Vec<&str> = q["$select"].split(',').chain(["@odata.etag"]).collect();
            let v: Vec<Value> = table(&mut db, what)
                .values()
                .map(|v| fields.iter().map(|f| (f.to_string(), v[*f].clone())).collect())
                .map(Value::Object)
                .collect();
            Json(json!({"value": v})).into_response()
        }
    };
    let app = Router::new()
        .route(
            "/v1.0/me/calendars",
            get(|h: HeaderMap| async move {
                if !authed(&h) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Json(
                    json!({"value": [{"id": "cal1", "name": "Calendario", "hexColor": "#0078d4"}]}),
                )
                .into_response()
            }),
        )
        .route(
            "/v1.0/me/calendars/cal1/events",
            get(list("events")).post(|State(st): State<St>, h: HeaderMap, Json(b): Json<Value>| {
                create(st, h, "events", b)
            }),
        )
        .route(
            "/v1.0/me/events/{id}",
            get(|State(st): State<St>, h: HeaderMap, Path(id): Path<String>| {
                one(st, h, "events", id)
            })
            .patch(
                |State(st): State<St>,
                 h: HeaderMap,
                 Path(id): Path<String>,
                 Json(b): Json<Value>| { change(st, h, "events", id, Some(b)) },
            )
            .delete(|State(st): State<St>, h: HeaderMap, Path(id): Path<String>| {
                change(st, h, "events", id, None)
            }),
        )
        .route(
            "/v1.0/me/contacts",
            get(list("contacts")).post(
                |State(st): State<St>, h: HeaderMap, Json(b): Json<Value>| {
                    create(st, h, "contacts", b)
                },
            ),
        )
        .route(
            "/v1.0/me/contacts/{id}",
            get(|State(st): State<St>, h: HeaderMap, Path(id): Path<String>| {
                one(st, h, "contacts", id)
            })
            .patch(
                |State(st): State<St>,
                 h: HeaderMap,
                 Path(id): Path<String>,
                 Json(b): Json<Value>| { change(st, h, "contacts", id, Some(b)) },
            )
            .delete(|State(st): State<St>, h: HeaderMap, Path(id): Path<String>| {
                change(st, h, "contacts", id, None)
            }),
        )
        .route(
            "/v1.0/$batch",
            post(|State(st): State<St>, h: HeaderMap, Json(b): Json<Value>| async move {
                if !authed(&h) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                let requests = b["requests"].as_array().unwrap();
                assert!(requests.len() <= 4);
                let db = st.lock().unwrap();
                let responses: Vec<Value> = requests
                    .iter()
                    .map(|r| {
                        let id = r["url"].as_str().unwrap().strip_prefix("/me/contacts/").unwrap();
                        let id = id.strip_suffix("/photo/$value").unwrap();
                        match db.photos.get(id) {
                            Some(p) => json!({"id": r["id"], "status": 200,
                                "headers": {"Content-Type": "image/gif"},
                                "body": STANDARD.encode(p)}),
                            None => json!({"id": r["id"], "status": 404, "body": {"error": {}}}),
                        }
                    })
                    .collect();
                Json(json!({ "responses": responses })).into_response()
            }),
        )
        .route(
            "/v1.0/me/contacts/{id}/photo/$value",
            put(
                |State(st): State<St>, h: HeaderMap, Path(id): Path<String>, b: Bytes| async move {
                    if !authed(&h) {
                        return StatusCode::UNAUTHORIZED;
                    }
                    assert_eq!(h["content-type"], "image/gif");
                    st.lock().unwrap().photos.insert(id, b.to_vec());
                    StatusCode::OK
                },
            ),
        )
        .with_state(st);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

/// Tokens: refresh "r1" gives "graph-1" for Graph; "viejo" does not have the permission.
async fn fake_tokens(scopes: Arc<Mutex<Vec<String>>>) -> Client {
    let app = Router::new().route(
        "/token",
        post(move |Form(f): Form<HashMap<String, String>>| {
            let scopes = scopes.clone();
            async move {
                scopes.lock().unwrap().push(f.get("scope").cloned().unwrap_or_default());
                if f["refresh_token"] == "viejo" {
                    return Json(
                        json!({"error": "invalid_grant", "error_description": "AADSTS65001"}),
                    );
                }
                Json(json!({"access_token": "graph-1", "refresh_token": "r1", "expires_in": 3600}))
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    Client {
        token_url: format!("http://{addr}/token"),
        ..Client::for_provider(OAuthProvider::Microsoft, "cid", None).unwrap()
    }
}

fn ms_account() -> NewAccount {
    let s = |h: &str| ServerConfig {
        host: h.into(),
        port: 993,
        security: Security::Tls,
        username: "ana@empresa.es".into(),
    };
    NewAccount {
        display_name: "Ana".into(),
        email: "ana@empresa.es".into(),
        imap: s("outlook.office365.com"),
        smtp: s("smtp.office365.com"),
        auth: AuthMethod::OAuth { provider: OAuthProvider::Microsoft },
        jmap: None,
    }
}

fn tokens(refresh: &str) -> Tokens {
    Tokens {
        access_token: "tok-m".into(),
        refresh_token: Some(refresh.into()),
        expires_at: Utc::now() + Duration::hours(1),
    }
}

const GIF: &[u8] = b"GIF89a\x01\0\x01\0\0\0\0;";

#[tokio::test]
async fn microsoft_calendar_and_contacts() {
    let st: St = Arc::default();
    {
        let mut db = st.lock().unwrap();
        let mut ev = json!({
            "id": "ev-srv", "iCalUId": "ical-srv", "subject": "Daily de equipo", "type": "seriesMaster",
            "body": {"contentType": "html", "content": "<p>Enlace</p>"},
            "location": {"displayName": "Teams"},
            "start": {"dateTime": "2026-12-18T08:30:00.0000000", "timeZone": "UTC"},
            "end": {"dateTime": "2026-12-18T08:45:00.0000000", "timeZone": "UTC"},
            "isAllDay": false,
            "recurrence": {"pattern": {"type": "weekly", "interval": 1, "daysOfWeek": ["friday"]},
                "range": {"type": "noEnd", "startDate": "2026-12-18"}}
        });
        bump(&mut db, &mut ev);
        db.events.insert("ev-srv".into(), ev);
        let mut c = json!({"id": "c-srv", "displayName": "Luis Gil",
            "emailAddresses": [{"address": "luis@empresa.es", "name": "Luis Gil"}],
            "businessPhones": [], "homePhones": [], "mobilePhone": "+34 600 000 000",
            "companyName": "Empresa", "personalNotes": ""});
        bump(&mut db, &mut c);
        db.contacts.insert("c-srv".into(), c);
        db.photos.insert("c-srv".into(), GIF.to_vec());
    }
    let base = fake_graph(st.clone()).await;
    let scopes = Arc::new(Mutex::new(Vec::new()));
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    svc.set_cloud_endpoints(CloudEndpoints { graph: base, ..Default::default() });
    svc.set_oauth_client(OAuthProvider::Microsoft, fake_tokens(scopes.clone()).await);

    // Authorised before calendar was requested: authorise again, leaving nothing halfway.
    let m = svc.add_oauth_account(&ms_account(), &tokens("viejo")).await.unwrap();
    let err = svc.link_cloud(m.id).await.unwrap_err();
    assert!(matches!(err, Error::ReauthRequired(id) if id == m.id), "{err}");
    assert!(svc.dav_accounts().unwrap().is_empty());

    svc.save_tokens(&m, &tokens("r1")).await.unwrap();
    let (dav, r) = svc.link_cloud(m.id).await.unwrap();
    assert_eq!(dav.name, "Microsoft · ana@empresa.es");
    assert_eq!(r.downloaded, 2, "{r:?}");
    let last = scopes.lock().unwrap().last().cloned().unwrap();
    assert!(last.contains("Calendars.ReadWrite") && last.contains("Contacts.ReadWrite"), "{last}");

    let cal = svc
        .store()
        .calendars()
        .unwrap()
        .into_iter()
        .find(|c| c.dav_account_id == Some(dav.id))
        .unwrap();
    assert_eq!(cal.calendar.color.as_deref(), Some("#0078d4"));
    let ev_id =
        svc.store().sync_items(rustlook_store::DavCollection::Calendar, cal.id).unwrap()[0].id;
    let ev = svc.store().event(ev_id).unwrap().event;
    assert_eq!(
        (ev.summary.as_str(), ev.description.as_str(), ev.rrule.as_deref()),
        ("Daily de equipo", "Enlace", Some("FREQ=WEEKLY;BYDAY=FR"))
    );
    let book = svc
        .store()
        .address_books()
        .unwrap()
        .into_iter()
        .find(|b| b.dav_account_id == Some(dav.id))
        .unwrap();
    let luis =
        svc.store().sync_items(rustlook_store::DavCollection::AddressBook, book.id).unwrap()[0].id;
    assert_eq!(svc.store().contact(luis).unwrap().contact.phones, ["+34 600 000 000"]);

    // Changes here: new (monthly) event and edited contact.
    let start = Utc.with_ymd_and_hms(2026, 12, 21, 10, 0, 0).unwrap();
    svc.store()
        .add_event(&NewEvent {
            calendar_id: cal.id,
            uid: String::new(),
            summary: "Cierre de mes".into(),
            description: String::new(),
            location: String::new(),
            start,
            end: start + Duration::hours(1),
            all_day: false,
            rrule: Some("FREQ=MONTHLY;BYMONTHDAY=21".into()),
            reminder: Default::default(),
        })
        .unwrap();
    let mut c = svc.store().contact(luis).unwrap().contact;
    c.organization = "Empresa S.A.".into();
    svc.store().update_contact(luis, &c).unwrap();
    let r = svc.sync_dav(dav.id).await.unwrap();
    assert_eq!((r.uploaded, r.downloaded, r.deleted), (2, 0, 0), "{r:?}");
    {
        let db = st.lock().unwrap();
        let new = db.events.values().find(|e| e["subject"] == "Cierre de mes").unwrap();
        assert_eq!(new["recurrence"]["pattern"]["type"], "absoluteMonthly");
        assert_eq!(db.contacts["c-srv"]["companyName"], "Empresa S.A.");
    }
    let r = svc.sync_dav(dav.id).await.unwrap();
    assert_eq!((r.uploaded, r.downloaded, r.deleted), (0, 0, 0), "{r:?}");

    // Only what changes is sent: the description keeps its format.
    let mut e = svc.store().event(ev_id).unwrap().event;
    e.summary = "Daily".into();
    svc.store().update_event(ev_id, &e).unwrap();
    let r = svc.sync_dav(dav.id).await.unwrap();
    assert_eq!((r.uploaded, r.merged), (1, 0), "{r:?}");
    {
        let db = st.lock().unwrap();
        let ev = &db.events["ev-srv"];
        assert_eq!(ev["subject"], "Daily");
        assert_eq!(ev["body"], json!({"contentType": "html", "content": "<p>Enlace</p>"}));
        assert_eq!(ev["recurrence"]["pattern"]["type"], "weekly");
    }

    // Both change Luis: with this setting, the server's name is used and ours waits. The phone,
    // changed only here, is uploaded.
    let mut conf = svc.settings();
    conf.calendar.conflicts = rustlook_core::ConflictPolicy::Server;
    svc.set_settings(&conf);
    svc.set_oauth_client(OAuthProvider::Microsoft, fake_tokens(scopes.clone()).await);
    {
        let mut db = st.lock().unwrap();
        let mut v = db.contacts["c-srv"].clone();
        v["displayName"] = json!("Luis (servidor)");
        bump(&mut db, &mut v);
        db.contacts.insert("c-srv".into(), v);
    }
    let mut c = svc.store().contact(luis).unwrap().contact;
    c.full_name = "Luis (aquí)".into();
    c.phones = vec!["+34 611 111 111".into()];
    svc.store().update_contact(luis, &c).unwrap();
    let r = svc.sync_dav(dav.id).await.unwrap();
    assert_eq!((r.merged, r.conflicts, r.uploaded), (1, 1, 1), "{r:?}");
    let c = svc.store().contact(luis).unwrap().contact;
    assert_eq!(
        (c.full_name.as_str(), c.phones),
        ("Luis (servidor)", vec!["+34 611 111 111".into()])
    );
    assert_eq!(st.lock().unwrap().contacts["c-srv"]["businessPhones"][0], "+34 611 111 111");
    let clash = svc.store().sync_conflicts().unwrap().remove(0);
    assert_eq!((clash.kept_local, &clash.fields[0].other), (false, &json!("Luis (aquí)")));

    // Deleted there but changed here: it is created again.
    let mut e = svc.store().event(ev_id).unwrap().event;
    e.location = "Zoom".into();
    svc.store().update_event(ev_id, &e).unwrap();
    st.lock().unwrap().events.remove("ev-srv");
    let r = svc.sync_dav(dav.id).await.unwrap();
    assert_eq!((r.uploaded, r.deleted), (1, 0), "{r:?}");
    let created = |st: &St| {
        st.lock().unwrap().events.values().any(|e| e["location"]["displayName"] == "Zoom")
    };
    assert!(created(&st));

    // Pictures: they come with the contact, go up with a new one, and go away if removed there.
    assert_eq!(svc.store().contact_photo(luis).unwrap().as_deref(), Some(GIF));
    let eva = {
        let s = svc.store();
        let mut c = s.contact(luis).unwrap().contact;
        c.uid = String::new();
        c.full_name = "Eva".into();
        let id = s.add_contact(&c).unwrap().id;
        s.set_contact_photo(id, Some(GIF)).unwrap();
        id
    };
    {
        let mut db = st.lock().unwrap();
        db.photos.clear();
        let mut v = db.contacts["c-srv"].clone();
        bump(&mut db, &mut v);
        db.contacts.insert("c-srv".into(), v);
    }
    svc.sync_dav(dav.id).await.unwrap();
    assert_eq!(svc.store().contact_photo(luis).unwrap(), None);
    assert_eq!(svc.store().contact_photo(eva).unwrap().as_deref(), Some(GIF));
    assert_eq!(st.lock().unwrap().photos.values().collect::<Vec<_>>(), [GIF]);

    // Deleting here deletes it there; deleting there deletes it here.
    svc.store().delete_event(ev_id).unwrap();
    st.lock().unwrap().contacts.remove("c-srv");
    let r = svc.sync_dav(dav.id).await.unwrap();
    assert_eq!(r.deleted, 2, "{r:?}");
    assert!(!created(&st));
    assert!(svc.store().contact(luis).is_err());
}
