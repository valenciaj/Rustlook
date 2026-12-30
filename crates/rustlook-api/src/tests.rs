// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use chrono::{TimeZone, Utc};
use rustlook_core::*;
use tower::ServiceExt;

pub(crate) fn state(require_token: bool) -> AppState {
    let service = Service::in_memory(Arc::new(rustlook_secrets::MemorySecrets::default())).unwrap();
    let mut s = service.store();
    let server = |h: &str| ServerConfig {
        host: h.into(),
        port: 993,
        security: Security::Tls,
        username: "ana".into(),
    };
    let acc = s
        .create_account(&NewAccount {
            auth: Default::default(),
            display_name: "Ana".into(),
            email: "ana@example.com".into(),
            imap: server("imap.example.com"),
            smtp: server("smtp.example.com"),
            jmap: None,
        })
        .unwrap();
    let inbox = s.upsert_folder(acc.id, "INBOX", "Bandeja", Some(FolderRole::Inbox)).unwrap();
    s.upsert_message(
        inbox,
        &NewMessage {
            uid: 1,
            message_id: None,
            in_reply_to: None,
            references: vec![],
            subject: "Hola mundo".into(),
            from: Some(Address { name: None, email: "x@example.org".into() }),
            to: vec![],
            cc: vec![],
            date: Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap(),
            flags: Flags::default(),
            size: 10,
            body_text: Some("cuerpo".into()),
            body_html: None,
            raw: None,
            attachments: vec![AttachmentData {
                filename: Some("informe año.pdf".into()),
                content_type: "application/pdf".into(),
                content_id: None,
                data: b"%PDF".to_vec(),
            }],
            keywords: vec![],
        },
    )
    .unwrap();
    s.add_api_token("test", "t0k3n").unwrap();
    drop(s);
    AppState { service: Arc::new(service), require_token }
}

pub(crate) async fn get(
    app: Router,
    uri: &str,
    token: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    send(app, "GET", uri, token, None).await
}

pub(crate) async fn send(
    app: Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    json: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let body = match json {
        Some(j) => {
            req = req.header("content-type", "application/json");
            Body::from(j.to_string())
        }
        None => Body::empty(),
    };
    let res = app.oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
}

#[tokio::test]
async fn local_mode_without_token() {
    let app = router(state(false));
    let (s, v) = get(app.clone(), "/v1/accounts", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v[0]["email"], "ana@example.com");
    let (s, v) = get(app.clone(), "/v1/accounts/1/folders", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v[0]["role"], "inbox");
    let (_, v) = get(app.clone(), "/v1/folders/1/messages?limit=10", None).await;
    assert_eq!(v[0]["subject"], "Hola mundo");
    let (_, v) = get(app.clone(), "/v1/messages/1/body", None).await;
    assert_eq!(v["text"], "cuerpo");
    let (_, v) = get(app.clone(), "/v1/search?q=mundo", None).await;
    assert_eq!(v.as_array().unwrap().len(), 1);
    let (_, m) = get(app.clone(), "/v1/messages/1", None).await;
    let (day, size) = (&m["date"].as_str().unwrap()[..10], &m["size"]);
    for (query, status, found) in [
        (format!("date_from={day}&min_size={size}&max_size={size}"), 200, 1),
        ("q=mundo&attachments_only=true".into(), 200, 1),
        ("sender=nadie".into(), 200, 0),
        ("account_id=1&include_trash=false".into(), 200, 1),
        ("q=".into(), 200, 0),
        ("include_trash=false".into(), 400, 0),
        ("date_from=ayer".into(), 400, 0),
        ("min_size=2&max_size=1".into(), 422, 0),
    ] {
        let (s, v) = get(app.clone(), &format!("/v1/search?{query}"), None).await;
        assert_eq!(s.as_u16(), status, "{query}: {v}");
        assert_eq!(v.as_array().map_or(0, Vec::len), found, "{query}: {v}");
    }
    let (s, _) = get(app, "/v1/accounts/99/folders", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn network_mode_requires_token() {
    let app = router(state(true));
    assert_eq!(get(app.clone(), "/health", None).await.0, StatusCode::OK);
    assert_eq!(get(app.clone(), "/v1/accounts", None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(get(app.clone(), "/v1/accounts", Some("malo")).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(get(app, "/v1/accounts", Some("t0k3n")).await.0, StatusCode::OK);
}

#[test]
fn openapi_is_3_2() {
    assert!(OPENAPI_YAML.starts_with("openapi: 3.2.0"));
}

#[tokio::test]
async fn create_and_delete_account() {
    let st = state(false);
    let app = router(st.clone());
    let server = serde_json::json!({
        "host": "mail.example.net", "port": 993, "security": "tls", "username": "bea"
    });
    let body = serde_json::json!({
        "display_name": "Bea", "email": "bea@example.net",
        "imap": server, "smtp": server, "password": "pw"
    });
    let (s, v) = send(app.clone(), "POST", "/v1/accounts", None, Some(body.clone())).await;
    assert_eq!(s, StatusCode::CREATED);
    assert!(v.get("password").is_none());
    let id = v["id"].as_i64().unwrap();
    assert_eq!(st.service.account_password(id).await.unwrap(), "pw");

    let (s, _) = send(app.clone(), "POST", "/v1/accounts", None, Some(body)).await;
    assert_eq!(s, StatusCode::CONFLICT, "email duplicado");

    let bad = serde_json::json!({"email": "x"});
    assert_eq!(
        send(app.clone(), "POST", "/v1/accounts", None, Some(bad)).await.0,
        StatusCode::BAD_REQUEST
    );

    let path = format!("/v1/accounts/{id}");
    assert_eq!(send(app.clone(), "DELETE", &path, None, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(send(app, "DELETE", &path, None, None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn jmap_accounts() {
    let app = router(state(false));
    let body = serde_json::json!({
        "display_name": "Bea", "email": "bea@example.net", "password": "t",
        "jmap": { "url": "https://example.net", "login": "token" }
    });
    let (s, v) = send(app.clone(), "POST", "/v1/accounts", None, Some(body.clone())).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["jmap"]["url"], "https://example.net");
    assert!(v.get("imap").is_none() && v.get("smtp").is_none(), "{v}");

    let path = format!("/v1/accounts/{}", v["id"]);
    let mut change = body.clone();
    change["jmap"] = serde_json::json!({ "url": "https://example.net", "username": "bea" });
    let (s, v) = send(app.clone(), "PUT", &path, None, Some(change.clone())).await;
    assert_eq!((s, &v["jmap"]["login"]), (StatusCode::OK, &"password".into()), "{v}");
    change["jmap"]["url"] = "http://example.net".into();
    let (s, _) = send(app, "PUT", &path, None, Some(change)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "the password would travel in the clear");
}

#[tokio::test]
async fn send_validates_input() {
    let app = router(state(false));
    let (s, _) = send(
        app.clone(),
        "POST",
        "/v1/accounts/1/send",
        None,
        Some(serde_json::json!({"subject": "x"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let no_rcpt = serde_json::json!({"to": [], "subject": "x", "body_text": "y"});
    let (s, _) = send(app.clone(), "POST", "/v1/accounts/1/send", None, Some(no_rcpt)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let ok = serde_json::json!({"to": [{"name": null, "email": "a@b.es"}], "subject": "x", "body_text": "y"});
    let (s, _) = send(app, "POST", "/v1/accounts/99/send", None, Some(ok)).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn attachments_endpoints() {
    let app = router(state(false));
    let (s, v) = get(app.clone(), "/v1/messages/1/attachments", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v[0]["filename"], "informe año.pdf");
    let (_, m) = get(app.clone(), "/v1/messages/1", None).await;
    assert_eq!(m["has_attachments"], true);

    let id = v[0]["id"].as_i64().unwrap();
    let req = Request::get(format!("/v1/attachments/{id}")).body(Body::empty()).unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "application/pdf");
    let cd = res.headers()["content-disposition"].to_str().unwrap().to_string();
    assert!(cd.contains("filename=\"informe a_o.pdf\""), "{cd}");
    assert!(cd.contains("filename*=UTF-8''informe%20a%C3%B1o.pdf"), "{cd}");
    assert_eq!(&to_bytes(res.into_body(), usize::MAX).await.unwrap()[..], b"%PDF");
    assert_eq!(get(app, "/v1/attachments/999", None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn message_actions_validate() {
    let app = router(state(false));
    let (s, _) = send(app.clone(), "DELETE", "/v1/messages/999", None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) =
        send(app.clone(), "POST", "/v1/messages/1/move", None, Some(serde_json::json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = send(
        app.clone(),
        "POST",
        "/v1/messages/1/move",
        None,
        Some(serde_json::json!({"folder_id": 999})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // No archive folder in the test account.
    let (s, _) = send(app.clone(), "POST", "/v1/messages/1/archive", None, None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    // Same flags: no need to contact the server.
    let (s, v) =
        send(app, "PATCH", "/v1/messages/1/flags", None, Some(serde_json::json!({"seen": false})))
            .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["flags"]["seen"], false);
}

#[tokio::test]
async fn unified_inbox_and_unknown_role() {
    let app = router(state(false));
    let (s, v) = get(app.clone(), "/v1/unified/inbox/messages?limit=5", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v[0]["subject"], "Hola mundo");
    let (s, v) = get(app.clone(), "/v1/unified/sent/messages", None).await;
    assert_eq!((s, v.as_array().unwrap().len()), (StatusCode::OK, 0));
    let (s, _) = get(app, "/v1/unified/otra/messages", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn update_account_keeps_password_when_omitted() {
    let st = state(false);
    st.service
        .add_account(
            &NewAccount {
                auth: Default::default(),
                display_name: "Luis".into(),
                email: "luis@example.com".into(),
                imap: ServerConfig {
                    host: "imap.example.com".into(),
                    port: 993,
                    security: Security::Tls,
                    username: "luis".into(),
                },
                smtp: ServerConfig {
                    host: "smtp.example.com".into(),
                    port: 587,
                    security: Security::Starttls,
                    username: "luis".into(),
                },
                jmap: None,
            },
            "clave1",
        )
        .await
        .unwrap();
    let svc = st.service.clone();
    let app = router(st);
    let body = serde_json::json!({
        "display_name": "Luis G.",
        "email": "luis@example.com",
        "imap": {"host": "imap.example.com", "port": 143, "security": "starttls", "username": "luis"},
        "smtp": {"host": "smtp.example.com", "port": 587, "security": "starttls", "username": "luis"}
    });
    let (s, v) = send(app.clone(), "PUT", "/v1/accounts/2", None, Some(body.clone())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (v["display_name"].as_str(), v["imap"]["port"].as_i64()),
        (Some("Luis G."), Some(143))
    );
    assert_eq!(svc.account_password(2).await.unwrap(), "clave1");

    let mut with_pw = body.clone();
    with_pw["password"] = "clave2".into();
    send(app.clone(), "PUT", "/v1/accounts/2", None, Some(with_pw)).await;
    assert_eq!(svc.account_password(2).await.unwrap(), "clave2");

    let mut dup = body;
    dup["email"] = "ana@example.com".into();
    let (s, _) = send(app, "PUT", "/v1/accounts/2", None, Some(dup)).await;
    assert_eq!(s, StatusCode::CONFLICT);
}

#[tokio::test]
async fn signature_and_templates_api() {
    let app = router(state(false));
    let (s, v) = send(
        app.clone(),
        "PUT",
        "/v1/accounts/1/signature",
        None,
        Some(serde_json::json!({"signature": "Ana"})),
    )
    .await;
    assert_eq!((s, v["signature"].as_str()), (StatusCode::OK, Some("Ana")));

    let body = serde_json::json!({"name": "Gracias", "body": "Muchas gracias."});
    let (s, v) = send(app.clone(), "POST", "/v1/templates", None, Some(body)).await;
    assert_eq!(s, StatusCode::OK);
    let id = v["id"].as_i64().unwrap();
    let (_, v) = get(app.clone(), "/v1/templates", None).await;
    assert_eq!(v[0]["name"], "Gracias");
    let (s, _) =
        send(app.clone(), "POST", "/v1/templates", None, Some(serde_json::json!({"name": ""})))
            .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = send(app.clone(), "DELETE", &format!("/v1/templates/{id}"), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = send(app, "DELETE", &format!("/v1/templates/{id}"), None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn signatures_and_blocks_api() {
    use serde_json::json;
    let app = router(state(false));
    let call = |method: &'static str, path: String, body| {
        let app = app.clone();
        async move { send(app, method, &path, None, body).await }
    };
    let url = "/v1/accounts/1/signatures".to_string();
    let image = json!({"filename": "l.png", "content_type": "image/png", "content_id": "l", "data": "AAE="});
    let list = json!([
        {"name": "Trabajo", "html": "<b>Ana</b> <img src='cid:l'>", "images": [image], "default": true},
        {"name": "Personal", "body": "Ana"},
    ]);
    let (s, v) = call("PUT", url.clone(), Some(list)).await;
    assert_eq!((s, v[0]["images"][0]["data"].as_str()), (StatusCode::OK, Some("AAE=")), "{v}");
    let (_, v) = get(app.clone(), &url, None).await;
    assert_eq!((v[0]["body"].as_str(), &v[1]["html"]), (Some("Ana [image]"), &json!(null)));
    let twice = json!([{"name": "a", "body": "x"}, {"name": "a", "body": "y"}]);
    let (s, _) = call("PUT", url.clone(), Some(twice)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = call("PUT", url, Some(json!([{"body": "x"}]))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = get(app.clone(), "/v1/accounts/99/signatures", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let blocks = "/v1/text-blocks".to_string();
    let table =
        json!({"name": "Tarifas", "html": "<table><tr><td>1 h</td><td>50 €</td></tr></table>"});
    let (s, v) = call("POST", blocks.clone(), Some(table)).await;
    assert_eq!((s, v["body"].as_str()), (StatusCode::OK, Some("| 1 h | 50 € |")));
    let one = format!("{blocks}/{}", v["id"]);
    let (s, _) = call("POST", blocks.clone(), Some(json!({"name": "Banco", "body": "ES00"}))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = get(app.clone(), &blocks, None).await;
    assert_eq!((v[0]["name"].as_str(), v[1]["name"].as_str()), (Some("Banco"), Some("Tarifas")));
    let (s, _) = call("PUT", one.clone(), Some(json!({"name": "Banco", "body": "x"}))).await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, v) = call("PUT", one.clone(), Some(json!({"name": "Precios", "body": "x"}))).await;
    assert_eq!((s, &v["html"]), (StatusCode::OK, &json!(null)));
    let (s, _) = call("DELETE", one.clone(), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = call("DELETE", one, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn aliases_api() {
    let app = router(state(false));
    let url = "/v1/accounts/1/aliases";
    let (s, v) = get(app.clone(), url, None).await;
    assert_eq!((s, v), (StatusCode::OK, serde_json::json!([])));
    let list = serde_json::json!([
        {"name": "Ventas", "email": "ventas@example.com"},
        {"name": null, "email": "ana.g@example.com"}
    ]);
    let (s, v) = send(app.clone(), "PUT", url, None, Some(list.clone())).await;
    assert_eq!((s, &v), (StatusCode::OK, &list));
    let (_, v) = get(app.clone(), url, None).await;
    assert_eq!(v, list);
    // Not an address: nothing changes.
    let bad = serde_json::json!([{"name": null, "email": "ventas"}]);
    let (s, _) = send(app.clone(), "PUT", url, None, Some(bad)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, v) = get(app.clone(), url, None).await;
    assert_eq!(v.as_array().unwrap().len(), 2);
    let (s, _) = get(app, "/v1/accounts/99/aliases", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn rules_api() {
    let app = router(state(false));
    let body = serde_json::json!({
        "name": "Facturas", "account_id": 1, "field": "subject", "contains": "factura",
        "action": "move", "target_folder_id": 1
    });
    let (s, v) = send(app.clone(), "POST", "/v1/rules", None, Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!((v["enabled"].as_bool(), v["action"].as_str()), (Some(true), Some("move")));
    let id = v["id"].as_i64().unwrap();
    let bad =
        serde_json::json!({"name": "x", "field": "subject", "contains": "y", "action": "move"});
    let (s, _) = send(app.clone(), "POST", "/v1/rules", None, Some(bad)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = send(
        app.clone(),
        "PATCH",
        &format!("/v1/rules/{id}"),
        None,
        Some(serde_json::json!({"enabled": false})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = get(app.clone(), "/v1/rules", None).await;
    assert_eq!(v[0]["enabled"], false);
    let (s, _) = send(app, "DELETE", &format!("/v1/rules/{id}"), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn autoreply_api() {
    let app = router(state(false));
    let (s, v) = get(app.clone(), "/v1/accounts/1/autoreply", None).await;
    assert_eq!((s, v["enabled"].as_bool()), (StatusCode::OK, Some(false)));
    let body = serde_json::json!({"enabled": true, "body": "De vacaciones", "until": "2027-01-07"});
    let (s, v) = send(app.clone(), "PUT", "/v1/accounts/1/autoreply", None, Some(body)).await;
    assert_eq!((s, v["until"].as_str()), (StatusCode::OK, Some("2027-01-07")));
    let empty = serde_json::json!({"enabled": true, "body": " "});
    let (s, _) = send(app.clone(), "PUT", "/v1/accounts/1/autoreply", None, Some(empty)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = get(app, "/v1/accounts/9/autoreply", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn calendar_and_contacts() {
    let app = router(state(false));
    let (s, cals) = get(app.clone(), "/v1/calendars", None).await;
    assert_eq!(s, StatusCode::OK);
    let cal = cals[0]["id"].as_i64().unwrap();

    let ev = serde_json::json!({
        "calendar_id": cal, "summary": "Yoga",
        "start": "2026-12-01T18:00:00Z", "end": "2026-12-01T19:00:00Z",
        "rrule": "FREQ=WEEKLY", "reminder": {"minutes": 30}
    });
    let (s, created) = send(app.clone(), "POST", "/v1/events", None, Some(ev)).await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    let id = created["id"].as_i64().unwrap();
    assert!(created["uid"].as_str().unwrap().ends_with("@rustlook"));
    assert_eq!(created["reminder"]["minutes"], 30);

    // December: 5 Tuesdays (1, 8, 15, 22, 29).
    let (s, ag) =
        get(app.clone(), "/v1/agenda?from=2026-12-01T00:00:00Z&to=2027-01-01T00:00:00Z", None)
            .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(ag.as_array().unwrap().len(), 5);
    assert_eq!(ag[0]["event"]["summary"], "Yoga");
    let (s, _) =
        get(app.clone(), "/v1/agenda?from=2027-01-01T00:00:00Z&to=2026-01-01T00:00:00Z", None)
            .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = get(app.clone(), "/v1/agenda?from=ayer", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let bad = serde_json::json!({"calendar_id": cal, "summary": "",
        "start": "2026-12-01T18:00:00Z", "end": "2026-12-01T19:00:00Z"});
    let (s, _) = send(app.clone(), "PUT", &format!("/v1/events/{id}"), None, Some(bad)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = send(app.clone(), "DELETE", &format!("/v1/events/{id}"), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = get(app.clone(), &format!("/v1/events/{id}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (_, books) = get(app.clone(), "/v1/address-books", None).await;
    let book = books[0]["id"].as_i64().unwrap();
    let c = serde_json::json!({"address_book_id": book, "full_name": "Pepe Pérez",
        "emails": ["pepe@example.org"]});
    let (s, contact) = send(app.clone(), "POST", "/v1/contacts", None, Some(c)).await;
    assert_eq!(s, StatusCode::CREATED);
    let photo = format!("/v1/contacts/{}/photo", contact["id"]);
    assert_eq!(get(app.clone(), &photo, None).await.0, StatusCode::NOT_FOUND);
    let (_, found) = get(app.clone(), "/v1/contacts?q=pepe", None).await;
    assert_eq!(found[0]["id"], contact["id"]);
    let (_, none) = get(app.clone(), "/v1/contacts?q=zzz", None).await;
    assert!(none.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn pictures_of_contacts_and_senders() {
    const GIF: &[u8] = b"GIF89a\x01\0\x01\0\0\0\0;";
    let st = state(false);
    let id = {
        let s = st.service.store();
        let c = rustlook_core::NewContact {
            address_book_id: s.address_books().unwrap()[0].id,
            full_name: "Equis".into(),
            // The sender of the message there is.
            emails: vec!["x@example.org".into()],
            ..Default::default()
        };
        let id = s.add_contact(&c).unwrap().id;
        s.set_contact_photo(id, Some(GIF)).unwrap();
        id
    };
    let app = router(st);
    for path in [format!("/v1/contacts/{id}/photo"), "/v1/messages/1/avatar".into()] {
        let req = Request::builder().uri(&path).body(Body::empty()).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert_eq!(res.headers()["content-type"], "image/gif");
        let data = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&data[..], GIF);
    }
    let (s, _) = get(app, "/v1/messages/999/avatar", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn categories_and_merging_contacts() {
    use serde_json::json;
    let app = router(state(false));
    let (_, books) = get(app.clone(), "/v1/address-books", None).await;
    let mut ids = vec![];
    for (name, category) in [("Eva Ruiz", "Trabajo"), ("Eva", "Amigos"), ("Leo", "Amigos")] {
        let c = json!({"address_book_id": books[0]["id"], "full_name": name, "emails": ["e@x.es"],
            "categories": [category], "custom": [{"label": "Talla", "value": "M"}]});
        let (s, c) = send(app.clone(), "POST", "/v1/contacts", None, Some(c)).await;
        assert_eq!(s, StatusCode::CREATED);
        assert_eq!(c["custom"][0]["label"], "Talla");
        ids.push(c["id"].clone());
    }
    let (_, categories) = get(app.clone(), "/v1/contact-categories", None).await;
    assert_eq!(categories, json!(["Amigos", "Trabajo"]));
    let post = async |path: &str, ids: serde_json::Value| {
        send(app.clone(), "POST", path, None, Some(json!({"contact_ids": ids}))).await
    };
    // Leo shares the address, but is someone else.
    for id in &ids[..2] {
        let (s, _) = post("/v1/contacts/duplicates/dismiss", json!([ids[2], id])).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
    }
    let (_, sets) = get(app.clone(), "/v1/contacts/duplicates", None).await;
    let mut pair = sets[0]["contact_ids"].as_array().unwrap().clone();
    pair.sort_by_key(|v| v.as_i64());
    assert_eq!((pair.as_slice(), &sets[0]["reasons"]), (&ids[..2], &json!(["email"])));

    let (s, p) = post("/v1/contacts/merge/preview", json!(ids[..2])).await;
    assert_eq!((s, &p["discarded"]), (StatusCode::OK, &json!(["Eva"])));
    assert_eq!((&p["deleted_from"], &p["too_many_emails"]), (&json!([]), &json!(false)));
    let (s, merged) = post("/v1/contacts/merge", json!(ids[..2])).await;
    assert_eq!((s, &merged["id"]), (StatusCode::OK, &ids[0]));
    assert_eq!(merged["categories"], json!(["Trabajo", "Amigos"]));
    assert_eq!(post("/v1/contacts/merge", json!(ids[..2])).await.0, StatusCode::NOT_FOUND);
    assert_eq!(post("/v1/contacts/merge", json!([])).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(post("/v1/contacts/merge", json!("x")).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn contact_groups_api() {
    use serde_json::json;
    let app = router(state(false));
    let (_, books) = get(app.clone(), "/v1/address-books", None).await;
    let c = json!({"address_book_id": books[0]["id"], "full_name": "Eva", "emails": ["e@x.es"]});
    let (_, eva) = send(app.clone(), "POST", "/v1/contacts", None, Some(c)).await;
    let new = json!({"name": "Equipo", "members": [{"contact_id": eva["id"]},
        {"name": "Luis", "email": "luis@x.es"}]});
    let (s, group) = send(app.clone(), "POST", "/v1/contact-groups", None, Some(new.clone())).await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(
        group["members"],
        json!([{"contact_id": eva["id"], "name": "Eva", "email": "e@x.es"},
            {"contact_id": null, "name": "Luis", "email": "luis@x.es"}])
    );
    let (_, list) = get(app.clone(), "/v1/contact-groups", None).await;
    assert_eq!(list, json!([group]));
    let url = format!("/v1/contact-groups/{}", group["id"]);
    assert_eq!(get(app.clone(), &url, None).await, (StatusCode::OK, group));

    let (s, _) = send(app.clone(), "POST", "/v1/contact-groups", None, Some(new)).await;
    assert_eq!(s, StatusCode::CONFLICT);
    let bad = json!({"name": "a, b"});
    let (s, _) = send(app.clone(), "POST", "/v1/contact-groups", None, Some(bad)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = send(app.clone(), "POST", "/v1/contact-groups", None, Some(json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, g) = send(app.clone(), "PUT", &url, None, Some(json!({"name": "Todos"}))).await;
    assert_eq!((s, &g["members"]), (StatusCode::OK, &json!([])));
    let (s, _) = send(app.clone(), "DELETE", &url, None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = get(app, &url, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn calendar_and_contact_files() {
    let app = router(state(false));
    let raw = |method: &str, path: &str, body: &str| {
        let req = Request::builder().method(method).uri(path).body(Body::from(body.to_string()));
        let app = app.clone();
        async move {
            let res = app.oneshot(req.unwrap()).await.unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
            (status, String::from_utf8(bytes.to_vec()).unwrap())
        }
    };
    let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
    let ics = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:a\nSUMMARY:Yoga\nDTSTART:20261201T180000Z\n\
        END:VEVENT\nBEGIN:VTODO\nUID:t\nSUMMARY:Pan\nEND:VTODO\nEND:VCALENDAR\n";
    let (s, r) = raw("POST", "/v1/calendars/1/ics", ics).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!((json(&r)["events"].clone(), json(&r)["tasks"].clone()), (1.into(), 1.into()));
    let (s, out) = raw("GET", "/v1/calendars/1/ics", "").await;
    assert_eq!(s, StatusCode::OK);
    assert!(out.contains("SUMMARY:Yoga") && out.contains("BEGIN:VTODO"), "{out}");
    assert_eq!(json(&raw("POST", "/v1/calendars/1/ics", &out).await.1)["duplicates"], 2);

    // More than axum's own limit (2 MB), as with photos.
    let photo = "A".repeat(3 * 1024 * 1024);
    let vcf = format!("BEGIN:VCARD\nFN:Ana\nPHOTO;ENCODING=b:{photo}\nEND:VCARD\n");
    let (s, r) = raw("POST", "/v1/address-books/1/vcf", &vcf).await;
    assert_eq!((s, json(&r)["imported"].clone()), (StatusCode::OK, 1.into()), "{r}");
    let (s, out) = raw("GET", "/v1/address-books/1/vcf", "").await;
    assert_eq!(s, StatusCode::OK);
    assert!(out.contains("FN:Ana"));

    for path in ["/v1/calendars/9/ics", "/v1/address-books/9/vcf"] {
        assert_eq!(raw("GET", path, "").await.0, StatusCode::NOT_FOUND);
    }
    assert_eq!(raw("POST", "/v1/calendars/9/ics", ics).await.0, StatusCode::NOT_FOUND);
    for path in ["/v1/calendars/1/ics", "/v1/address-books/1/vcf"] {
        assert_eq!(raw("POST", path, "hola").await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }
}

#[tokio::test]
async fn dav_accounts_api() {
    let app = router(state(false));
    let (s, list) = get(app.clone(), "/v1/dav-accounts", None).await;
    assert_eq!((s, list), (StatusCode::OK, serde_json::json!([])));
    let bad = serde_json::json!({"url": "no es una url", "username": "a", "password": "b"});
    let (s, _) = send(app.clone(), "POST", "/v1/dav-accounts", None, Some(bad)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) =
        send(app.clone(), "POST", "/v1/dav-accounts", None, Some(serde_json::json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let g = serde_json::json!({"account_id": 9});
    let (s, _) = send(app.clone(), "POST", "/v1/dav-accounts/cloud", None, Some(g)).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = send(app.clone(), "POST", "/v1/dav-accounts/9/sync", None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = send(app, "DELETE", "/v1/dav-accounts/9", None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn crypto_keys_and_account_settings() {
    let st = state(false);
    let app = || router(st.clone());
    let acc = st.service.store().accounts().unwrap()[0].id;
    let (s, k) = send(
        app(),
        "POST",
        "/v1/crypto/keys/generate",
        None,
        Some(serde_json::json!({"method": "pgp", "name": "Ana", "email": "ana@example.com"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{k}");
    assert_eq!(k["has_secret"], true);
    assert_eq!(k["emails"][0], "ana@example.com");
    let id = k["id"].as_i64().unwrap();

    // Import a public key in base64.
    let other = rustlook_crypto_public();
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(other);
    let (s, k2) = send(
        app(),
        "POST",
        "/v1/crypto/keys/import",
        None,
        Some(serde_json::json!({"data": data})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{k2}");
    assert_eq!(k2["has_secret"], false);
    let (s, e) = send(
        app(),
        "POST",
        "/v1/crypto/keys/import",
        None,
        Some(serde_json::json!({"data": "aG9sYQ=="})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    let (_, list) = get(app(), "/v1/crypto/keys", None).await;
    assert_eq!(list.as_array().unwrap().len(), 2);

    // Account settings: own keys only.
    let put = |key: i64| serde_json::json!({"account_id": 0, "method": "pgp", "pgp_key_id": key, "sign_by_default": true});
    let (s, _) = send(
        app(),
        "PUT",
        &format!("/v1/accounts/{acc}/crypto"),
        None,
        Some(put(k2["id"].as_i64().unwrap())),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, c) =
        send(app(), "PUT", &format!("/v1/accounts/{acc}/crypto"), None, Some(put(id))).await;
    assert_eq!(s, StatusCode::OK, "{c}");
    assert_eq!(c["account_id"], acc);
    assert_eq!(c["sign_by_default"], true);
    let (s, _) = get(app(), "/v1/accounts/999/crypto", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // A normal message is not protected.
    let msg = st.service.store().search("Hola", None, 10).unwrap()[0].id;
    let (s, v) = get(app(), &format!("/v1/messages/{msg}/opened"), None).await;
    assert_eq!((s, v), (StatusCode::OK, serde_json::Value::Null));

    let (s, _) = send(app(), "DELETE", &format!("/v1/crypto/keys/{id}"), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = get(app(), &format!("/v1/crypto/keys/{id}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// Someone else's OpenPGP public key.
fn rustlook_crypto_public() -> String {
    let st = state(false);
    let svc = st.service.clone();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
            svc.generate_pgp_key("Luis", "luis@example.com").await.unwrap().public
        })
    })
    .join()
    .unwrap()
}

#[tokio::test]
async fn threads() {
    let st = state(false);
    {
        let mut s = st.service.store();
        let m = |uid, mid: &str, irt: Option<&str>, day| NewMessage {
            uid,
            message_id: Some(mid.into()),
            in_reply_to: irt.map(str::to_string),
            references: irt.into_iter().map(str::to_string).collect(),
            subject: "Re: Cena".into(),
            from: None,
            to: vec![],
            cc: vec![],
            date: Utc.with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap(),
            flags: Flags::default(),
            size: 1,
            body_text: None,
            body_html: None,
            raw: None,
            attachments: vec![],
            keywords: vec![],
        };
        s.upsert_message(1, &m(2, "<a@x>", None, 2)).unwrap();
        s.upsert_message(1, &m(3, "<b@x>", Some("<a@x>"), 3)).unwrap();
    }
    let app = router(st);
    let (s, v) = get(app.clone(), "/v1/folders/1/threads", None).await;
    assert_eq!(s, StatusCode::OK);
    let v = v.as_array().unwrap();
    assert_eq!(v.len(), 2);
    assert_eq!(v[0]["subject"], "Cena");
    assert_eq!(v[0]["messages"].as_array().unwrap().len(), 2);
    assert_eq!(v[0]["messages"][1]["in_reply_to"], "<a@x>");
    let (s, v) = get(app.clone(), "/v1/messages/3/thread", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v.as_array().unwrap().len(), 2);
    assert_eq!(get(app, "/v1/folders/9/threads", None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn labels_and_virtual_folders() {
    let st = state(false);
    // Without a real IMAP server: labels only locally.
    let mut conf = st.service.settings();
    conf.labels.sync_to_server = false;
    st.service.set_settings(&conf);
    let app = || router(st.clone());

    let (s, v) = get(app(), "/v1/labels", None).await;
    assert_eq!((s, v.as_array().unwrap().len()), (StatusCode::OK, 5));
    let label = serde_json::json!({"name": "Viajes", "color": "#3584e4"});
    let (s, v) = send(app(), "POST", "/v1/labels", None, Some(label.clone())).await;
    assert_eq!((s, &v["keyword"]), (StatusCode::CREATED, &serde_json::json!("viajes")));
    let trips = v["id"].as_i64().unwrap();
    assert_eq!(send(app(), "POST", "/v1/labels", None, Some(label)).await.0, StatusCode::CONFLICT);
    let bad = serde_json::json!({"name": "X", "color": "azul"});
    let (s, _) = send(app(), "PUT", &format!("/v1/labels/{trips}"), None, Some(bad)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);

    let (s, v) = send(
        app(),
        "PUT",
        "/v1/messages/1/labels",
        None,
        Some(serde_json::json!({"labels": [trips, 1]})),
    )
    .await;
    assert_eq!((s, &v["labels"]), (StatusCode::OK, &serde_json::json!([1, trips])));
    let (_, v) = get(app(), &format!("/v1/labels/{trips}/messages"), None).await;
    assert_eq!(v[0]["subject"], "Hola mundo");
    let (s, _) = send(
        app(),
        "PUT",
        "/v1/messages/1/labels",
        None,
        Some(serde_json::json!({"labels": [999]})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let folder = serde_json::json!({"name": "Viajes sin leer", "label_id": trips, "unread_only": true,
            "date_to": "2030-01-31", "max_size": 1_000_000});
    let (s, v) = send(app(), "POST", "/v1/virtual-folders", None, Some(folder)).await;
    assert_eq!((s, &v["unread_only"]), (StatusCode::CREATED, &serde_json::json!(true)));
    assert_eq!((&v["date_to"], &v["sender"]), (&"2030-01-31".into(), &"".into()));
    let id = v["id"].as_i64().unwrap();
    let (_, v) = get(app(), &format!("/v1/virtual-folders/{id}/messages"), None).await;
    assert_eq!(v.as_array().unwrap().len(), 1);
    let upd = serde_json::json!({"name": "Nada", "query": "asunto:inexistente"});
    let (s, v) = send(app(), "PUT", &format!("/v1/virtual-folders/{id}"), None, Some(upd)).await;
    assert_eq!((s, &v["label_id"]), (StatusCode::OK, &serde_json::Value::Null));
    let (_, v) = get(app(), &format!("/v1/virtual-folders/{id}/messages"), None).await;
    assert!(v.as_array().unwrap().is_empty());
    let (s, _) = send(app(), "DELETE", &format!("/v1/virtual-folders/{id}"), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = send(app(), "DELETE", &format!("/v1/labels/{trips}"), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(get(app(), "/v1/virtual-folders/1", None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn spam_endpoints() {
    let st = state(false);
    let app = || router(st.clone());
    let (s, v) = get(app(), "/v1/spam", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["learned"], serde_json::json!({"spam": 0, "ham": 0}));
    assert_eq!(v["ready"], false);
    let msg = st.service.store().search("Hola", None, 10).unwrap()[0].id;
    let (s, v) = get(app(), &format!("/v1/messages/{msg}/spam"), None).await;
    assert_eq!((s, v["score"].as_f64()), (StatusCode::OK, Some(0.5)));
    st.service.train_spam(msg, true).unwrap();
    let (_, v) = get(app(), "/v1/spam", None).await;
    assert_eq!(v["learned"]["spam"], 1);
    let (s, _) =
        send(app(), "POST", &format!("/v1/messages/{msg}/spam"), None, Some(serde_json::json!({})))
            .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // The test account has no junk folder.
    let (s, e) = send(
        app(),
        "POST",
        &format!("/v1/messages/{msg}/spam"),
        None,
        Some(serde_json::json!({"is_spam": true})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    assert!(e["error"].as_str().unwrap().contains("junk folder"));
    let (s, _) = get(app(), "/v1/messages/999/spam", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = send(app(), "DELETE", "/v1/spam", None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = get(app(), "/v1/spam", None).await;
    assert_eq!(v["learned"]["spam"], 0);
}

#[tokio::test]
async fn archive_status_and_errors() {
    let app = router(state(false));
    let (s, v) = send(app.clone(), "GET", "/v1/archive", None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!((v["auto"].as_bool(), v["older_than_days"].as_u64()), (Some(false), Some(180)));
    // The test account has no archive folder: nothing is pending.
    assert_eq!(v["pending"], 0);
    let (s, v) = send(app.clone(), "POST", "/v1/archive/run", None, None).await;
    assert_eq!((s, v["archived"].as_u64()), (StatusCode::OK, Some(0)));
    let (s, _) = send(
        app.clone(),
        "POST",
        "/v1/messages/archive",
        None,
        Some(serde_json::json!({"ids": [1]})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) =
        send(app.clone(), "POST", "/v1/messages/archive", None, Some(serde_json::json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) =
        send(app, "POST", "/v1/messages/archive", None, Some(serde_json::json!({"ids": [999]})))
            .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn import_endpoints() {
    let st = state(false);
    let app = || router(st.clone());
    let (s, v) = get(app(), "/v1/import/thunderbird-profiles", None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v.is_array());

    let dir = tempfile::tempdir().unwrap();
    let mbox = dir.path().join("Archivo.mbox");
    std::fs::write(&mbox, "From - Mon Jan  2 10:00:00 2023\nSubject: x\n\nhola\n").unwrap();
    let body = serde_json::json!({"kind": "mbox", "path": mbox});
    let (s, v) = send(app(), "POST", "/v1/import/plan", None, Some(body)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, serde_json::json!([{"source": "Archivo", "target": "Imported/Archivo"}]));

    let body = serde_json::json!({"kind": "pst", "path": dir.path().join("no.pst")});
    let (s, v) = send(app(), "POST", "/v1/import/plan", None, Some(body)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains("does not exist"));
    let body = serde_json::json!({"kind": "zip", "path": "/tmp"});
    assert_eq!(
        send(app(), "POST", "/v1/import/plan", None, Some(body)).await.0,
        StatusCode::BAD_REQUEST
    );
    let body = serde_json::json!({"account_id": 999, "kind": "mbox", "path": mbox});
    assert_eq!(send(app(), "POST", "/v1/import", None, Some(body)).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn export_endpoint() {
    use serde_json::json;
    let st = state(false);
    let raw = "Subject: Dos\r\n\r\nhola\r\n";
    let m = rustlook_mail::parse::parse_message(2, Default::default(), 9, None, raw.as_bytes());
    let (folder, id) = {
        let mut s = st.service.store();
        let folder = s.upsert_folder(1, "Archivo", "Archivo", None).unwrap();
        (folder, s.upsert_message(folder, &m).unwrap())
    };
    let app = router(st);
    let dir = tempfile::tempdir().unwrap();
    let export = async |mut body: serde_json::Value| {
        body["path"] = json!(dir.path());
        send(app.clone(), "POST", "/v1/export", None, Some(body)).await
    };
    let (s, v) = export(json!({"format": "eml", "ids": [id]})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!((v["exported"].as_i64(), v["failed"].as_i64()), (Some(1), Some(0)));
    let path = std::path::Path::new(v["path"].as_str().unwrap());
    let file = std::fs::read_dir(path).unwrap().next().unwrap().unwrap().path();
    assert_eq!(std::fs::read_to_string(file).unwrap(), raw);
    let (s, v) = export(json!({"format": "mbox", "folder_id": folder, "subfolders": true})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["path"].as_str().unwrap().ends_with("Archivo.mbox"));

    assert_eq!(export(json!({"format": "mbox"})).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        export(json!({"format": "mbox", "folder_id": folder, "account_id": 1})).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(export(json!({"format": "mbox", "account_id": 999})).await.0, StatusCode::NOT_FOUND);
    let body = json!({"format": "mbox", "ids": [id], "path": dir.path().join("no")});
    let (s, _) = send(app.clone(), "POST", "/v1/export", None, Some(body)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn tasks_api() {
    let app = router(state(false));
    let (_, cals) = get(app.clone(), "/v1/calendars", None).await;
    assert_eq!(cals[0]["tasks"], true);
    let cal = cals[0]["id"].as_i64().unwrap();
    let new = |summary: &str, due: Option<&str>| serde_json::json!({"calendar_id": cal, "summary": summary, "due": due, "priority": 1});
    let (s, a) = send(
        app.clone(),
        "POST",
        "/v1/tasks",
        None,
        Some(new("Pagar luz", Some("2026-12-20T10:00:00Z"))),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(a["status"], "needs_action");
    let id = a["id"].as_i64().unwrap();
    send(app.clone(), "POST", "/v1/tasks", None, Some(new("Sin fecha", None))).await;
    let (s, _) = send(app.clone(), "POST", "/v1/tasks", None, Some(new(" ", None))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = send(
        app.clone(),
        "POST",
        "/v1/tasks",
        None,
        Some(serde_json::json!({"calendar_id": 999, "summary": "x"})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (_, list) = get(app.clone(), "/v1/tasks", None).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[0]["summary"], "Pagar luz");

    let uri = format!("/v1/tasks/{id}/status");
    let (s, done) =
        send(app.clone(), "PATCH", &uri, None, Some(serde_json::json!({"status": "completed"})))
            .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(done["percent"], 100);
    assert!(done["completed"].is_string());
    let (_, list) = get(app.clone(), "/v1/tasks", None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let (_, list) = get(app.clone(), "/v1/tasks?include_closed=true", None).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[1]["status"], "completed");

    let uri = format!("/v1/tasks/{id}");
    let (s, t) = send(app.clone(), "PUT", &uri, None, Some(new("Pagar la luz", None))).await;
    assert_eq!(
        (s, t["summary"].as_str(), t["status"].as_str()),
        (StatusCode::OK, Some("Pagar la luz"), Some("needs_action"))
    );
    let (s, _) = send(app.clone(), "DELETE", &uri, None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = get(app, &uri, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn task_relations_api() {
    let app = router(state(false));
    let call = async |method: &str, uri: &str, body: Option<serde_json::Value>| {
        send(app.clone(), method, uri, None, body).await
    };
    let new = |uid: &str| serde_json::json!({"calendar_id": 1, "uid": uid, "summary": uid});
    let (_, main) = call("POST", "/v1/tasks", Some(new("obra"))).await;
    let mut wall = new("pared");
    wall["parent_uid"] = "obra".into();
    wall["labels"] = serde_json::json!(["Casa"]);
    let (_, wall) = call("POST", "/v1/tasks", Some(wall)).await;
    let mut paint = new("pintar");
    paint["parent_uid"] = "obra".into();
    paint["depends_on"] = serde_json::json!(["pared"]);
    let (_, paint) = call("POST", "/v1/tasks", Some(paint)).await;
    assert_eq!(paint["waiting_for"][0], "pared");
    let done = || Some(serde_json::json!({"status": "completed"}));
    let paint = format!("/v1/tasks/{}/status", paint["id"]);
    assert_eq!(call("PATCH", &paint, done()).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    call("PATCH", &format!("/v1/tasks/{}/status", wall["id"]), done()).await;
    let main = format!("/v1/tasks/{}", main["id"]);
    let (_, t) = call("GET", &main, None).await;
    assert_eq!((&t["progress"], &t["subtasks"]), (&50.into(), &2.into()));
    assert_eq!(call("GET", "/v1/task-lists/1", None).await.1["progress"], 50);
    let (_, l) = call("GET", "/v1/tasks?include_closed=true&label=casa", None).await;
    assert_eq!((l.as_array().unwrap().len(), &l[0]["uid"]), (1, &"pared".into()));
    assert_eq!(call("PATCH", &paint, done()).await.0, StatusCode::OK);
    assert_eq!(call("DELETE", &main, None).await.0, StatusCode::NO_CONTENT);
    let (_, l) = call("GET", "/v1/tasks?include_closed=true", None).await;
    assert!(l.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn task_lists_api() {
    let app = router(state(false));
    let call = async |method: &str, uri: &str, body: Option<serde_json::Value>| {
        send(app.clone(), method, uri, None, body).await
    };
    let name = |n: &str| Some(serde_json::json!({ "name": n }));
    let (s, list) = call("POST", "/v1/task-lists", name("Compra")).await;
    assert_eq!(
        (s, &list["events"], &list["open"]),
        (StatusCode::CREATED, &false.into(), &0.into())
    );
    let uri = format!("/v1/task-lists/{}", list["id"]);
    let task = serde_json::json!({"calendar_id": list["id"], "summary": "Pan"});
    assert_eq!(call("POST", "/v1/tasks", Some(task)).await.0, StatusCode::CREATED);
    let (s, renamed) = call("PATCH", &uri, name("Súper")).await;
    assert_eq!((s, &renamed["name"]), (StatusCode::OK, &"Súper".into()));
    assert_eq!(renamed["open"], 1);
    assert_eq!(call("GET", &uri, None).await.1, renamed);
    let (_, all) = call("GET", "/v1/task-lists", None).await;
    assert_eq!(all.as_array().unwrap().len(), 2);

    // Without a name, in an account that does not exist, an event in it.
    assert_eq!(call("POST", "/v1/task-lists", name(" ")).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    let body = serde_json::json!({"name": "x", "dav_account_id": 99});
    assert_eq!(call("POST", "/v1/task-lists", Some(body)).await.0, StatusCode::NOT_FOUND);
    let event = serde_json::json!({"calendar_id": list["id"], "summary": "Yoga",
        "start": "2026-12-01T10:00:00Z", "end": "2026-12-01T11:00:00Z"});
    assert_eq!(call("POST", "/v1/events", Some(event)).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    // "Personal" is also a calendar.
    let personal = format!("/v1/task-lists/{}", all[0]["id"]);
    assert_eq!(call("DELETE", &personal, None).await.0, StatusCode::UNPROCESSABLE_ENTITY);

    assert_eq!(call("DELETE", &uri, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call("DELETE", &uri, None).await.0, StatusCode::NOT_FOUND);
    let (_, tasks) = call("GET", "/v1/tasks", None).await;
    assert!(tasks.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn scheduled_and_follow_up_endpoints() {
    let st = state(false);
    let app = || router(st.clone());
    let acc = st.service.store().accounts().unwrap()[0].id;
    let msg = serde_json::json!({
        "to": [{"email": "pepe@example.org"}], "subject": "Luego", "body_text": "hola"
    });
    // Without recipients → 422; broken JSON → 400.
    let (s, _) = send(
        app(),
        "POST",
        &format!("/v1/accounts/{acc}/scheduled"),
        None,
        Some(serde_json::json!({"send_at": "2030-01-01T08:00:00Z",
            "message": {"to": [], "subject": "x", "body_text": ""}})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) =
        send(app(), "POST", &format!("/v1/accounts/{acc}/scheduled"), None, Some(msg.clone()))
            .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = send(
        app(),
        "POST",
        &format!("/v1/accounts/{acc}/scheduled"),
        None,
        Some(serde_json::json!({"send_at": "2030-01-01T08:00:00Z", "message": msg,
            "follow_up_days": 3})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let id = v["id"].as_i64().unwrap();
    assert_eq!((v["status"].as_str(), v["follow_up_days"].as_u64()), (Some("pending"), Some(3)));
    let (s, v) = get(app(), "/v1/scheduled", None).await;
    assert_eq!((s, v.as_array().unwrap().len()), (StatusCode::OK, 1));
    let (s, v) = send(
        app(),
        "PATCH",
        &format!("/v1/scheduled/{id}"),
        None,
        Some(serde_json::json!({"send_at": "2030-01-02T09:30:00Z"})),
    )
    .await;
    assert_eq!((s, v["send_at"].as_str()), (StatusCode::OK, Some("2030-01-02T09:30:00Z")));
    let (s, v) = send(app(), "DELETE", &format!("/v1/scheduled/{id}"), None, None).await;
    assert_eq!((s, v["subject"].as_str()), (StatusCode::OK, Some("Luego")));
    let (s, _) = get(app(), &format!("/v1/scheduled/{id}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Follow-up days out of range when sending.
    let (s, _) = send(
        app(),
        "POST",
        &format!("/v1/accounts/{acc}/send?follow_up_days=0"),
        None,
        Some(serde_json::json!({"to": [{"email": "pepe@example.org"}], "subject": "x",
            "body_text": ""})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);

    let out = OutgoingMessage {
        to: vec![Address { name: None, email: "pepe@example.org".into() }],
        subject: "Presupuesto".into(),
        ..Default::default()
    };
    let f = st.service.track_follow_up(acc, "<p@ana>", &out, 2).unwrap();
    let (s, v) = get(app(), "/v1/follow-ups", None).await;
    assert_eq!((s, v[0]["status"].as_str()), (StatusCode::OK, Some("waiting")));
    let (s, v) = send(
        app(),
        "POST",
        &format!("/v1/follow-ups/{}/snooze", f.id),
        None,
        Some(serde_json::json!({"days": 5})),
    )
    .await;
    assert_eq!((s, v["subject"].as_str()), (StatusCode::OK, Some("Presupuesto")));
    let (s, _) = send(app(), "DELETE", &format!("/v1/follow-ups/{}", f.id), None, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, v) = get(app(), "/v1/follow-ups", None).await;
    assert!(v.as_array().unwrap().is_empty());
    let (_, v) = get(app(), "/v1/follow-ups?all=true", None).await;
    assert_eq!(v[0]["status"].as_str(), Some("dismissed"));
    let (s, _) = send(app(), "DELETE", "/v1/follow-ups/999", None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn batch_actions() {
    use serde_json::json;
    let app = router(state(false));
    let post = |body| send(app.clone(), "POST", "/v1/messages/batch", None, Some(body));
    // Already unread: no need to contact the server. What does not exist counts as failed.
    let (s, v) = post(json!({"ids": [1, 1, 999], "action": "unread"})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!((v["done"].as_u64(), v["failed"].as_u64()), (Some(1), Some(1)));
    assert_eq!(v["errors"].as_array().unwrap().len(), 1);
    // The test account has no archive folder.
    let (s, v) = post(json!({"ids": [1], "action": "archive"})).await;
    assert_eq!((s, v["failed"].as_u64()), (StatusCode::OK, Some(1)));
    for (body, status) in [
        (json!({"ids": [1], "action": "move", "folder_id": 999}), StatusCode::NOT_FOUND),
        (json!({"ids": [1], "action": "add_label", "label_id": 999}), StatusCode::NOT_FOUND),
        (json!({"ids": [1], "action": "move"}), StatusCode::BAD_REQUEST),
        (json!({"ids": [1], "action": "explode"}), StatusCode::BAD_REQUEST),
        (json!({"action": "read"}), StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(post(body.clone()).await.0, status, "{body}");
    }
}

#[tokio::test]
async fn storage_not_set_up() {
    let app = router(state(false));
    let (s, v) = get(app.clone(), "/v1/storage", None).await;
    assert_eq!((s, &v["enabled"]), (StatusCode::OK, &serde_json::json!(false)));
    let (s, v) = get(app.clone(), "/v1/shared-files", None).await;
    assert_eq!((s, v), (StatusCode::OK, serde_json::json!([])));
    let (s, _) = send(app.clone(), "POST", "/v1/storage/sync", None, None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let file =
        serde_json::json!({"filename": "a", "content_type": "text/plain", "data": "aG9sYQ=="});
    let (s, _) = send(app.clone(), "POST", "/v1/shared-files", None, Some(file)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) =
        send(app.clone(), "POST", "/v1/shared-files", None, Some(serde_json::json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(get(app.clone(), "/v1/shared-files/9", None).await.0, StatusCode::NOT_FOUND);
    let (s, _) = send(app, "DELETE", "/v1/shared-files/9", None, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn translation_endpoints() {
    use serde_json::json;
    let st = state(false);
    // Nobody listens there.
    let nowhere = || "http://127.0.0.1:1".to_string();
    st.service.set_translation_endpoints(rustlook_service::translate::TranslationEndpoints {
        jev: nowhere(),
        openai: nowhere(),
    });
    let app = || router(st.clone());
    let plain = st.service.store().search("Hola", None, 10).unwrap()[0].clone();
    let text = "Guten Tag, anbei die Rechnung.".to_string();
    let m = NewMessage {
        uid: 2,
        message_id: None,
        in_reply_to: None,
        references: vec![],
        subject: "Rechnung".into(),
        from: None,
        to: vec![],
        cc: vec![],
        date: Utc.with_ymd_and_hms(2026, 12, 2, 0, 0, 0).unwrap(),
        flags: Flags::default(),
        size: 0,
        body_text: Some(text),
        body_html: None,
        raw: None,
        attachments: vec![],
        keywords: vec![],
    };
    let id = st.service.store().upsert_message(plain.folder_id, &m).unwrap();
    let language = format!("/v1/messages/{id}/language");
    let translation = format!("/v1/messages/{id}/translation?model=mine");

    // Turned off, nothing is asked.
    let (s, v) = get(app(), &language, None).await;
    assert_eq!((s, v), (StatusCode::OK, serde_json::Value::Null));
    let (s, _) = send(app(), "POST", &translation, None, None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(get(app(), "/v1/messages/999/language", None).await.0, StatusCode::NOT_FOUND);

    let change = json!({"translation": {"enabled": true, "model": "mine", "view": "above"}});
    let (s, v) = send(app(), "PATCH", "/v1/settings", None, Some(change)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["translation"]["models"].as_array().unwrap().len(), 5);
    // Without keys.
    assert_eq!(get(app(), &language, None).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    let keys = json!({"jev": "a", "openai": "b"});
    let (s, _) = send(app(), "PUT", "/v1/translation/keys", None, Some(keys)).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(get(app(), &language, None).await.0, StatusCode::BAD_GATEWAY);
    assert_eq!(send(app(), "POST", &translation, None, None).await.0, StatusCode::BAD_GATEWAY);
    let (s, _) = send(app(), "PUT", "/v1/translation/keys", None, Some(json!({"jev": ""}))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, v) = get(app(), "/v1/translation", None).await;
    let status =
        json!({"enabled": true, "model": "mine", "has_jev_key": false, "has_openai_key": true});
    assert_eq!((s, v), (StatusCode::OK, status));
}

#[tokio::test]
async fn unsubscribe_endpoints() {
    let st = state(false);
    let app = || router(st.clone());
    let plain = st.service.store().search("Hola", None, 10).unwrap()[0].clone();
    let uri = |id: i64| format!("/v1/messages/{id}/unsubscribe");
    let (s, v) = get(app(), &uri(plain.id), None).await;
    assert_eq!((s, v), (StatusCode::OK, serde_json::Value::Null));
    let (s, _) = send(app(), "POST", &uri(plain.id), None, None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = get(app(), &uri(999), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let raw = b"From: x@example.org\r\nSubject: Boletin\r\n\
        List-Unsubscribe: <https://example.org/baja>\r\n\r\nx";
    let m = NewMessage {
        uid: 2,
        message_id: None,
        in_reply_to: None,
        references: vec![],
        subject: "Boletin".into(),
        from: None,
        to: vec![],
        cc: vec![],
        date: Utc.with_ymd_and_hms(2026, 12, 2, 0, 0, 0).unwrap(),
        flags: Flags::default(),
        size: 0,
        body_text: None,
        body_html: None,
        raw: Some(raw.to_vec()),
        attachments: vec![],
        keywords: vec![],
    };
    let id = st.service.store().upsert_message(plain.folder_id, &m).unwrap();
    let (s, v) = get(app(), &uri(id), None).await;
    let web = serde_json::json!({"method": "web", "url": "https://example.org/baja"});
    assert_eq!((s, v), (StatusCode::OK, web));
    let (s, e) = send(app(), "POST", &uri(id), None, None).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(e["error"].as_str().unwrap().contains("https://example.org/baja"));
}

#[tokio::test]
async fn snooze_messages() {
    use serde_json::json;
    let st = state(false);
    let app = router(st.clone());
    let put = async |id: i64, body| {
        send(app.clone(), "PUT", &format!("/v1/messages/{id}/snooze"), None, Some(body)).await
    };
    let count = async |uri: &str| get(app.clone(), uri, None).await.1.as_array().unwrap().len();
    let tomorrow = Utc::now() + chrono::Duration::days(1);
    let until = json!({"until": tomorrow});

    let (s, v) = put(1, until.clone()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["snoozed_until"].is_string());
    assert_eq!(count("/v1/folders/1/messages").await, 0);
    assert_eq!(count("/v1/snoozed").await, 1);
    let (s, v) = send(app.clone(), "DELETE", "/v1/messages/1/snooze", None, None).await;
    assert_eq!((s, &v["snoozed_until"]), (StatusCode::OK, &json!(null)));
    assert_eq!(count("/v1/folders/1/messages").await, 1);

    let batch = |body| send(app.clone(), "POST", "/v1/messages/batch", None, Some(body));
    let (s, v) = batch(json!({"ids": [1, 999], "action": "snooze", "until": tomorrow})).await;
    assert_eq!((s, &v["done"], &v["failed"]), (StatusCode::OK, &json!(1), &json!(1)));
    let (_, v) = batch(json!({"ids": [1], "action": "unsnooze"})).await;
    assert_eq!(v["done"], 1);

    assert_eq!(
        put(1, json!({"until": "2020-01-01T00:00:00Z"})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        put(1, json!({"until": "2099-01-01T00:00:00Z"})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(put(1, json!({})).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(put(999, until.clone()).await.0, StatusCode::NOT_FOUND);
    // The same folder, now as the Trash.
    st.service.store().upsert_folder(1, "INBOX", "Papelera", Some(FolderRole::Trash)).unwrap();
    assert_eq!(put(1, until).await.0, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn phishing_report_or_null() {
    let st = state(false);
    let folder = st.service.store().message(1).unwrap().folder_id;
    let msg = NewMessage {
        uid: 99,
        message_id: None,
        in_reply_to: None,
        references: vec![],
        subject: "x".into(),
        from: Some(Address {
            name: Some("info@bank.com".into()),
            email: "x@evil.example.net".into(),
        }),
        to: vec![],
        cc: vec![],
        date: Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap(),
        flags: Flags::default(),
        size: 10,
        body_text: Some("hola".into()),
        body_html: None,
        raw: None,
        attachments: vec![],
        keywords: vec![],
    };
    let id = st.service.store().upsert_message(folder, &msg).unwrap();
    let app = router(st);
    let (code, v) = get(app.clone(), "/v1/messages/1/phishing", None).await;
    assert_eq!((code, v), (StatusCode::OK, serde_json::Value::Null));
    let (_, v) = get(app.clone(), &format!("/v1/messages/{id}/phishing"), None).await;
    assert_eq!(v["level"], "danger");
    assert_eq!(v["reasons"][0]["kind"], "name_shows_other_address");
    assert_eq!(v["reasons"][0]["shown"], "info@bank.com");
    let (code, _) = get(app, "/v1/messages/999/phishing", None).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
}

/// What the other tests do not touch, so that every operation is compared with the document.
#[tokio::test]
async fn reads_and_changes_of_each_resource() {
    let st = state(false);
    let app = router(st.clone());
    let call = async |method: &str, uri: &str, body: Option<serde_json::Value>| {
        let (s, v) = send(app.clone(), method, uri, None, body).await;
        assert!(s.is_success(), "{method} {uri}: {s} {v}");
        v
    };
    use serde_json::json;
    assert_eq!(call("GET", "/health", None).await["version"], env!("CARGO_PKG_VERSION"));
    call("GET", "/openapi.yaml", None).await;
    assert_eq!(call("GET", "/v1/accounts/1", None).await["email"], "ana@example.com");
    call("GET", "/v1/accounts/1/crypto", None).await;

    let calendar = json!({"name": "Trabajo", "color": "#3584e4"});
    let calendar = call("POST", "/v1/calendars", Some(calendar)).await["id"].clone();
    let mut event = json!({"calendar_id": calendar, "summary": "Yoga", "all_day": true,
        "start": "2026-12-01T00:00:00Z", "end": "2026-12-02T00:00:00Z"});
    let url = format!("/v1/events/{}", call("POST", "/v1/events", Some(event.clone())).await["id"]);
    event["reminder"] = "none".into();
    call("PUT", &url, Some(event)).await;
    assert_eq!(call("GET", &url, None).await["reminder"], "none");
    assert!(call("GET", &format!("{url}/organizer"), None).await["organizer"].is_null());
    let task = json!({"calendar_id": calendar, "summary": "Pagar"});
    let task = call("POST", "/v1/tasks", Some(task)).await;
    assert_eq!(call("GET", &format!("/v1/tasks/{}", task["id"]), None).await, task);
    call("DELETE", &format!("/v1/calendars/{calendar}"), None).await;

    let book = call("GET", "/v1/address-books", None).await[0]["id"].clone();
    let mut contact = json!({"address_book_id": book, "full_name": "Eva", "emails": ["e@x.es"]});
    let created = call("POST", "/v1/contacts", Some(contact.clone())).await;
    let url = format!("/v1/contacts/{}", created["id"]);
    contact["phones"] = json!(["600 000 000"]);
    call("PUT", &url, Some(contact)).await;
    assert_eq!(call("GET", &url, None).await["phones"][0], "600 000 000");
    call("DELETE", &url, None).await;

    let label = json!({"name": "Casa", "color": "#e01b24"});
    let url = format!("/v1/labels/{}", call("POST", "/v1/labels", Some(label)).await["id"]);
    let label = json!({"name": "Hogar", "color": "#e01b24"});
    assert_eq!(call("PUT", &url, Some(label)).await["name"], "Hogar");
    let folder = call("POST", "/v1/virtual-folders", Some(json!({"name": "Todo"}))).await;
    assert_eq!(call("GET", "/v1/virtual-folders", None).await[0], folder);
    let url = format!("/v1/virtual-folders/{}", folder["id"]);
    assert_eq!(call("GET", &url, None).await, folder);

    let later = json!({"send_at": "2030-01-01T00:00:00Z",
        "message": {"to": [{"email": "a@b.es"}], "subject": "x", "body_text": "y"}});
    let later = call("POST", "/v1/accounts/1/scheduled", Some(later)).await;
    assert_eq!(call("GET", &format!("/v1/scheduled/{}", later["id"]), None).await, later);

    let key = json!({"method": "smime", "name": "Ana", "email": "ana@example.com"});
    let key = call("POST", "/v1/crypto/keys/generate", Some(key)).await;
    assert_eq!(call("GET", &format!("/v1/crypto/keys/{}", key["id"]), None).await, key);

    assert_eq!(call("GET", "/v1/storage", None).await["has_secret"], false);
    call("PUT", "/v1/storage/secret", Some(json!({"secret": "s"}))).await;
    assert_eq!(call("GET", "/v1/storage", None).await["has_secret"], true);
    let test = json!({"storage": {"endpoint": ""}, "secret": "x"});
    let (s, _) = send(app.clone(), "POST", "/v1/storage/test", None, Some(test)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let done = call("POST", "/v1/storage/restore", None).await;
    assert_eq!(done, json!({"moved": 0, "missing": 0}));
    let other = json!({"storage": {"endpoint": "s3.example.com", "bucket": "b"}, "secret": "x"});
    let (s, _) = send(app.clone(), "POST", "/v1/storage/move", None, Some(other)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = send(app.clone(), "POST", "/v1/storage/move", None, Some(json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn receipt_endpoints() {
    use serde_json::json;
    let st = state(false);
    let app = || router(st.clone());
    let plain = st.service.store().search("Hola", None, 10).unwrap()[0].clone();
    let uri = |id: i64| format!("/v1/messages/{id}/receipts");
    let nothing = json!({"request": null, "requested": false, "received": []});
    let (s, v) = get(app(), &uri(plain.id), None).await;
    assert_eq!((s, &v), (StatusCode::OK, &nothing));
    let send_it = Some(json!({"send": true}));
    let (s, _) = send(app(), "POST", &uri(plain.id), None, send_it.clone()).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(get(app(), &uri(999), None).await.0, StatusCode::NOT_FOUND);

    let raw = b"From: x@example.org\r\nMessage-ID: <r@example.org>\r\nSubject: Aviso\r\n\
        Disposition-Notification-To: otro@example.org\r\n\r\nx";
    let m = NewMessage {
        uid: 2,
        message_id: Some("<r@example.org>".into()),
        in_reply_to: None,
        references: vec![],
        subject: "Aviso".into(),
        from: Some(Address { name: None, email: "x@example.org".into() }),
        to: vec![],
        cc: vec![],
        date: Utc.with_ymd_and_hms(2026, 12, 2, 0, 0, 0).unwrap(),
        flags: Flags::default(),
        size: 0,
        body_text: None,
        body_html: None,
        raw: Some(raw.to_vec()),
        attachments: vec![],
        keywords: vec![],
    };
    let id = st.service.store().upsert_message(plain.folder_id, &m).unwrap();
    let (s, v) = get(app(), &uri(id), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["request"]["to"][0]["email"], "otro@example.org");
    assert_eq!((&v["request"]["elsewhere"], &v["request"]["answer"]), (&json!(true), &json!(null)));
    let (s, _) = send(app(), "POST", &uri(id), None, Some(json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn notes_api() {
    use serde_json::{Value, json};
    let app = router(state(false));
    let call = async |method: &str, uri: &str, body: Option<Value>| {
        send(app.clone(), method, uri, None, body).await
    };
    let (s, group) = call("POST", "/v1/note-groups", Some(json!({"name": "Casa"}))).await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, _) = call("POST", "/v1/note-groups", Some(json!({"name": "casa"}))).await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, _) = call("POST", "/v1/note-groups", Some(json!({"name": " "}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);

    let new = json!({"title": "Compra", "body": "pan y café", "group_id": group["id"]});
    let (s, note) = call("POST", "/v1/notes", Some(new)).await;
    assert_eq!((s, note["color"].as_str()), (StatusCode::CREATED, Some("#fff1a1")));
    let (s, _) = call("POST", "/v1/notes", Some(json!({"body": "suelta"}))).await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, _) = call("POST", "/v1/notes", Some(json!({"title": ""}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = call("POST", "/v1/notes", Some(json!({"title": "x", "group_id": 99}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let count = async |uri: &str| call("GET", uri, None).await.1.as_array().unwrap().len();
    assert_eq!(count("/v1/notes").await, 2);
    assert_eq!(count("/v1/notes?q=cafe").await, 1);
    assert_eq!(count(&format!("/v1/notes?group_id={}", group["id"])).await, 1);

    let url = format!("/v1/notes/{}", note["id"]);
    let change = json!({"title": "Compra", "color": "#c0e0ff", "pinned": true});
    let (s, changed) = call("PUT", &url, Some(change)).await;
    assert_eq!((s, &changed["group_id"]), (StatusCode::OK, &Value::Null));
    assert_eq!(call("GET", &url, None).await.1, changed);
    assert_eq!(call("DELETE", &url, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call("GET", &url, None).await.0, StatusCode::NOT_FOUND);

    let url = format!("/v1/note-groups/{}", group["id"]);
    let (_, renamed) = call("PUT", &url, Some(json!({"name": "Hogar"}))).await;
    assert_eq!(call("GET", "/v1/note-groups", None).await.1, json!([renamed]));
    assert_eq!(call("DELETE", &url, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(count("/v1/note-groups").await, 0);
}

/// Same field changed here and on the server: listed, and settled with either version.
#[tokio::test]
async fn sync_conflicts_api() {
    use rustlook_core::{ConflictPolicy, NewContact};
    use rustlook_store::DavCollection::AddressBook;
    let st = state(false);
    let ids: Vec<i64> = {
        let s = st.service.store();
        let acc = s.add_dav_account("Nube", "https://dav.example.com/", "ana").unwrap();
        let book = s.ensure_dav_collection(AddressBook, acc.id, "https://x/b/", "B", None).unwrap();
        let contact = |uid: &str, name: &str| NewContact {
            address_book_id: book,
            uid: uid.into(),
            full_name: name.into(),
            ..Default::default()
        };
        let save = |uid: &str, name: &str| {
            let v = serde_json::to_value(contact(uid, name)).unwrap();
            s.save_remote(AddressBook, uid, Some(name), &v, None, ConflictPolicy::Newest).unwrap();
        };
        ["a", "b"]
            .iter()
            .map(|uid| {
                save(uid, "Ana");
                let id = s.sync_items(AddressBook, book).unwrap().last().unwrap().id;
                s.update_contact(id, &contact(uid, "Ana (aquí)")).unwrap();
                save(uid, "Ana (servidor)");
                id
            })
            .collect()
    };
    let app = router(st);
    let (s, list) = get(app.clone(), "/v1/sync-conflicts", None).await;
    assert_eq!((s, list.as_array().unwrap().len()), (StatusCode::OK, 2));
    assert_eq!((&list[0]["kind"], &list[0]["title"]), (&"contact".into(), &"Ana (aquí)".into()));
    assert_eq!(list[0]["fields"][0]["other"], "Ana (servidor)");
    for (i, version) in ["local", "server"].iter().enumerate() {
        let uri = format!("/v1/sync-conflicts/{}/resolve", list[i]["id"]);
        let bad = serde_json::json!({"use": "ninguna"});
        let (s, _) = send(app.clone(), "POST", &uri, None, Some(bad)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let choice = serde_json::json!({"use": version});
        let (s, _) = send(app.clone(), "POST", &uri, None, Some(choice.clone())).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let (s, _) = send(app.clone(), "POST", &uri, None, Some(choice)).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
    for (id, name) in ids.iter().zip(["Ana (aquí)", "Ana (servidor)"]) {
        let (_, c) = get(app.clone(), &format!("/v1/contacts/{id}"), None).await;
        assert_eq!(c["full_name"], name);
    }
    let (_, list) = get(app, "/v1/sync-conflicts", None).await;
    assert_eq!(list, serde_json::json!([]));
}
