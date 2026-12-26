// SPDX-License-Identifier: GPL-3.0-or-later
//! What changes something on the mail server, from start to end and only with the API. Skipped
//! without `RUSTLOOK_TEST_IMAP` and `RUSTLOOK_TEST_SMTP` (see `scripts/`).

use crate::{AppState, router, tests};
use axum::Router;
use axum::http::StatusCode;
use serde_json::{Value, json};
use std::sync::Arc;

/// A request that must go well.
async fn call(app: &Router, method: &str, uri: &str, body: Option<Value>) -> Value {
    let (s, v) = tests::send(app.clone(), method, uri, None, body).await;
    assert!(s.is_success(), "{method} {uri}: {s} {v}");
    v
}

fn server(var: &str, security: &str, username: &str) -> Option<Value> {
    let addr = std::env::var(var).ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    Some(json!({"host": host, "port": port, "security": security, "username": username}))
}

/// Mail to import: a meeting, a newsletter and three more messages.
fn mbox(tag: u32) -> String {
    let message = |id: &str, headers: &str, body: &str| {
        format!(
            "From pepe@example.org Tue Dec  1 08:00:00 2026\n\
             From: Pepe <pepe@example.org>\nTo: nora@example.com\nSubject: {id}\n\
             Date: Tue, 1 Dec 2026 08:00:00 +0000\nMessage-ID: <{id}.{tag}@example.org>\n\
             MIME-Version: 1.0\n{headers}\n{body}\n\n"
        )
    };
    let ics = format!(
        "BEGIN:VCALENDAR\nVERSION:2.0\nMETHOD:REQUEST\nBEGIN:VEVENT\nUID:api{tag}@x\n\
         DTSTAMP:20261201T080000Z\nDTSTART:20270115T090000Z\nDTEND:20270115T100000Z\n\
         SUMMARY:Plan\nORGANIZER:mailto:pepe@example.org\n\
         ATTENDEE;RSVP=TRUE:mailto:nora@example.com\nEND:VEVENT\nEND:VCALENDAR"
    );
    [
        message("meeting", "Content-Type: text/calendar; method=REQUEST\n", &ics),
        message("news", "List-Unsubscribe: <mailto:baja@example.org>\n", "Ofertas"),
        message("one", "", "Uno"),
        message("two", "", "Dos"),
        message("three", "", "Tres"),
    ]
    .concat()
}

#[tokio::test]
async fn mail_from_start_to_end() {
    let (Some(imap), Some(smtp)) = (
        server("RUSTLOOK_TEST_IMAP", "tls", "nora@example.com"),
        // The test SMTP server only knows Ana.
        server("RUSTLOOK_TEST_SMTP", "starttls", "ana@example.com"),
    ) else {
        eprintln!("test servers not set: test skipped");
        return;
    };
    let secrets = Arc::new(rustlook_secrets::MemorySecrets::default());
    let service =
        rustlook_service::Service::in_memory(secrets).unwrap().with_insecure_tls_for_tests();
    let app = router(AppState { service: Arc::new(service), require_token: false });
    let get = async |uri: &str| call(&app, "GET", uri, None).await;
    let post = async |uri: &str, body: Value| call(&app, "POST", uri, Some(body)).await;
    let tag = std::process::id();

    let account = json!({
        "display_name": "Nora", "email": "nora@example.com",
        "imap": imap, "smtp": smtp, "password": "secreto"
    });
    let id = post("/v1/accounts", account).await["id"].as_i64().unwrap();
    let account = format!("/v1/accounts/{id}");
    call(&app, "POST", &format!("{account}/sync"), None).await;
    let role = async |role: &str| {
        let folders = get(&format!("{account}/folders")).await;
        let all = folders.as_array().unwrap();
        all.iter().find(|f| f["role"] == role).unwrap()["id"].as_i64().unwrap()
    };
    let trash = role("trash").await;
    call(&app, "POST", &format!("/v1/folders/{trash}/empty"), None).await;

    // Folders and importing into one of them.
    let new = json!({"name": format!("API {tag}")});
    let top = post(&format!("{account}/folders"), new).await["id"].as_i64().unwrap();
    let top = format!("/v1/folders/{top}");
    let name = format!("Pruebas {tag}");
    let renamed = call(&app, "PATCH", &top, Some(json!({"name": name}))).await;
    assert_eq!(renamed["name"], name.as_str());
    let settings = json!({"import": {"root_folder": name}});
    call(&app, "PATCH", "/v1/settings", Some(settings)).await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Viejo");
    std::fs::write(&file, mbox(tag)).unwrap();
    let source = json!({"account_id": id, "kind": "mbox", "path": file});
    assert_eq!(post("/v1/import", source).await["imported"], 5);
    call(&app, "POST", &format!("{account}/sync"), None).await;
    let message = async |subject: &str| {
        let found = get(&format!("/v1/search?q=subject:{subject}")).await;
        let all = found.as_array().unwrap();
        all.iter().find(|m| m["subject"] == subject).unwrap()["id"].as_i64().unwrap()
    };

    // An invitation and a newsletter.
    let meeting = format!("/v1/messages/{}/invitation", message("meeting").await);
    assert_eq!(get(&meeting).await["state"], "open");
    let answer = post(&format!("{meeting}/answer"), json!({"answer": "accepted"})).await;
    let event = answer["event_id"].as_i64().unwrap();
    let organizer = get(&format!("/v1/events/{event}/organizer")).await;
    assert_eq!(organizer["organizer"], "pepe@example.org");
    let news = format!("/v1/messages/{}/unsubscribe", message("news").await);
    assert_eq!(get(&news).await["method"], "email");
    call(&app, "POST", &news, None).await;

    // A meeting of one's own.
    let calendar = get("/v1/calendars").await[0]["id"].as_i64().unwrap();
    let event = post(
        "/v1/events",
        json!({"calendar_id": calendar, "summary": "Diseño",
               "start": "2027-01-14T09:00:00Z", "end": "2027-01-14T10:00:00Z"}),
    )
    .await;
    let meeting = format!("/v1/events/{}/meeting", event["id"]);
    let guests = json!({"account_id": id, "guests": [{"name": null, "email": "bea@example.org"}]});
    call(&app, "PUT", &meeting, Some(guests)).await;
    assert_eq!(get(&meeting).await["guests"][0]["status"], "needs_action");
    call(&app, "DELETE", &meeting, None).await;

    // Drafts, sending now and sending something scheduled.
    let mut out = json!({
        "to": [{"name": null, "email": "bea@example.org"}],
        "subject": "Hola", "body_text": "Desde la API"
    });
    let drafts = format!("{account}/drafts");
    let draft = post(&drafts, json!({"message": out})).await["draft_id"].clone();
    out["body_text"] = "Desde la API, corregido".into();
    let again = post(&drafts, json!({"message": out, "draft_id": draft})).await;
    assert_eq!(again["draft_id"], draft);
    let draft = draft.as_str().unwrap().replace('<', "%3C").replace('>', "%3E");
    call(&app, "DELETE", &format!("{drafts}?draft_id={draft}"), None).await;
    let sent = post(&format!("{account}/send?follow_up_days=2"), out.clone()).await;
    assert_eq!(sent["saved_to_sent"], true);
    let later = json!({"send_at": "2030-01-01T00:00:00Z", "message": out});
    let later = post(&format!("{account}/scheduled"), later).await["id"].as_i64().unwrap();
    let now = call(&app, "POST", &format!("/v1/scheduled/{later}/send"), None).await;
    assert_eq!(now["sent"], true, "{now}");

    // Organising: each message goes to a different folder.
    let one = format!("/v1/messages/{}", message("one").await);
    call(&app, "PATCH", &format!("{one}/flags"), Some(json!({"flagged": true}))).await;
    let to = json!({"folder_id": role("drafts").await});
    call(&app, "POST", &format!("{one}/move"), Some(to)).await;
    call(&app, "POST", &format!("{account}/sync"), None).await;
    let one = format!("/v1/messages/{}", message("one").await);
    call(&app, "POST", &format!("{one}/archive"), None).await;
    let two = message("two").await;
    assert_eq!(post("/v1/messages/batch/deletion", json!({"ids": [two]})).await["forever"], 0);
    assert_eq!(post("/v1/messages/archive", json!({"ids": [two]})).await["archived"], 1);
    let three = format!("/v1/messages/{}", message("three").await);
    call(&app, "POST", &format!("{three}/spam"), Some(json!({"is_spam": true}))).await;
    call(&app, "POST", &format!("{account}/sync"), None).await;
    for subject in ["one", "two", "three"] {
        call(&app, "DELETE", &format!("/v1/messages/{}", message(subject).await), None).await;
    }

    let deletion = get(&format!("{top}/deletion")).await;
    assert_eq!(deletion, json!({"messages": 2, "subfolders": 1, "rules": 0, "forever": false}));
    call(&app, "DELETE", &top, None).await;
    call(&app, "POST", &format!("/v1/folders/{trash}/empty"), None).await;
    let (s, _) = tests::get(app.clone(), &top, None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}
