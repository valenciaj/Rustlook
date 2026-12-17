// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use chrono::{TimeZone, Utc};
use rustlook_core::*;
use tower::ServiceExt;

fn state(require_token: bool) -> AppState {
    let mut s = Store::open_in_memory().unwrap();
    let server = |h: &str| ServerConfig {
        host: h.into(),
        port: 993,
        security: Security::Tls,
        username: "ana".into(),
    };
    let acc = s
        .create_account(&NewAccount {
            display_name: "Ana".into(),
            email: "ana@example.com".into(),
            imap: server("imap.example.com"),
            smtp: server("smtp.example.com"),
        })
        .unwrap();
    let inbox = s.upsert_folder(acc.id, "INBOX", "Bandeja", Some(FolderRole::Inbox)).unwrap();
    s.upsert_message(
        inbox,
        &NewMessage {
            uid: 1,
            message_id: None,
            in_reply_to: None,
            subject: "Hola mundo".into(),
            from: Some(Address { name: None, email: "x@example.org".into() }),
            to: vec![],
            cc: vec![],
            date: Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap(),
            flags: Flags::default(),
            size: 10,
            body_text: Some("cuerpo".into()),
            body_html: None,
        },
    )
    .unwrap();
    s.add_api_token("test", "t0k3n").unwrap();
    AppState { store: Arc::new(Mutex::new(s)), require_token }
}

async fn get(app: Router, uri: &str, token: Option<&str>) -> (StatusCode, serde_json::Value) {
    let mut req = Request::get(uri);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let res = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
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
