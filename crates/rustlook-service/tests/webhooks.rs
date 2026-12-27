// SPDX-License-Identifier: GPL-3.0-or-later
//! Mail events with real IMAP and SMTP servers. Skipped if `RUSTLOOK_TEST_SMTP` or
//! `RUSTLOOK_TEST_IMAP` are missing.

use rustlook_core::{
    Address, NewAccount, NewWebhook, OutgoingMessage, Security, ServerConfig, WebhookDetail,
};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use serde_json::{Value, json};
use std::sync::Arc;

const USER: &str = "ana@example.com";

fn server(var: &str, security: Security) -> Option<ServerConfig> {
    let addr = std::env::var(var).ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    Some(ServerConfig {
        host: host.into(),
        port: port.parse().ok()?,
        security,
        username: USER.into(),
    })
}

fn queued(svc: &Service, id: i64) -> Vec<Value> {
    let store = svc.store();
    let mut out = Vec::new();
    while let Some(d) = store.next_delivery(id, chrono::Utc::now()).unwrap() {
        store.delete_delivery(d.id).unwrap();
        out.push(serde_json::from_str(&d.payload).unwrap());
    }
    out
}

#[tokio::test]
async fn mail_received_and_sent() {
    let (Some(imap), Some(smtp)) = (
        server("RUSTLOOK_TEST_IMAP", Security::Tls),
        server("RUSTLOOK_TEST_SMTP", Security::Starttls),
    ) else {
        return;
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    let new = NewAccount {
        display_name: "Ana".into(),
        email: USER.into(),
        imap,
        smtp,
        auth: Default::default(),
        jmap: None,
    };
    let acc = svc.add_account(&new, "secreto").await.unwrap();
    let hook = NewWebhook {
        name: String::new(),
        url: "https://example.com".into(),
        enabled: true,
        events: ["mail.received", "mail.sent", "mail.send_failed"].map(String::from).into(),
        accounts: None,
        detail: WebhookDetail::Full,
    };
    let hook = svc.add_webhook(hook, None).unwrap().0.id;

    // What was already in the mailbox is not new.
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(queued(&svc, hook), Vec::<Value>::new());

    // Other tests use the same mailbox.
    let subject = format!("Webhook {}", std::process::id());
    let raw = format!(
        "From: Bea <bea@example.org>\r\nTo: {USER}\r\nSubject: {subject}\r\n\r\n¿Vienes?\r\n"
    );
    let mut c = svc.imap_connect(&acc).await.unwrap();
    c.append("INBOX", None, raw.as_bytes()).await.unwrap();
    c.logout().await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    let got = queued(&svc, hook);
    let mine: Vec<_> = got.iter().filter(|v| v["data"]["subject"] == subject.as_str()).collect();
    assert_eq!(mine.len(), 1, "{got:?}");
    assert_eq!(mine[0]["type"], "mail.received");
    assert_eq!(mine[0]["account"], json!({"kind": "mail", "id": acc.id, "email": USER}));
    assert_eq!(mine[0]["data"]["text"].as_str().unwrap().trim(), "¿Vienes?");
    let id = mine[0]["data"]["id"].as_i64().unwrap();
    assert_eq!(svc.store().message(id).unwrap().subject, subject);

    let out = OutgoingMessage {
        to: vec![Address { name: None, email: "bea@example.org".into() }],
        bcc: vec![Address { name: None, email: "oculto@example.org".into() }],
        subject: subject.clone(),
        body_text: "Sí".into(),
        ..Default::default()
    };
    let report = svc.send_tracked(acc.id, &out, None).await.unwrap();
    let got = queued(&svc, hook);
    let sent: Vec<_> = got.iter().filter(|v| v["type"] == "mail.sent").collect();
    assert_eq!(sent.len(), 1, "{got:?}");
    let data = &sent[0]["data"];
    assert_eq!(data["subject"], subject.as_str());
    assert_eq!(data["to"][0]["email"], "bea@example.org");
    let id = report.message_id.unwrap();
    assert_eq!(
        data["message_id"].as_str().unwrap().trim_matches(['<', '>']),
        id.trim_matches(['<', '>'])
    );
    assert!(!sent[0].to_string().contains("oculto"), "the Bcc stays here");
}
