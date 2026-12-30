// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use axum::{Json, Router, extract::State as Shared, http::HeaderMap, routing::post};
use rustlook_core::config::{Config, TranslationConfig};
use rustlook_core::{Flags, NewMessage};
use rustlook_secrets::MemorySecrets;
use std::sync::Arc;

type Requests = Arc<Mutex<Vec<(String, Value)>>>;

/// Services that keep what they receive. Jev always answers `language`; OpenAI, the texts in
/// capitals, except the marks.
async fn servers(language: &'static str) -> (TranslationEndpoints, Requests) {
    let seen = Requests::default();
    let key = |h: &HeaderMap| h["authorization"].to_str().unwrap().to_string();
    let jev = move |Shared(seen): Shared<Requests>, h: HeaderMap, Json(v): Json<Value>| async move {
        seen.lock().unwrap().push((key(&h), v));
        Json(json!({ "model": "jev-1.14.0", "answers": { "language": {
            "type": "choice", "choice": language, "confidence": 0.9,
            "probabilities": { language: 0.95, "it": 0.05 },
        }}}))
    };
    let openai = move |Shared(seen): Shared<Requests>, h: HeaderMap, Json(v): Json<Value>| async move {
        seen.lock().unwrap().push((key(&h), v.clone()));
        if v["model"] == "old" && !v["reasoning"].is_null() {
            let e = json!({ "error": { "message": "no", "param": "reasoning.effort" }});
            return (axum::http::StatusCode::BAD_REQUEST, Json(e));
        }
        if v["model"] == "unknown" {
            let e = json!({ "error": { "message": "no such model", "param": "model" }});
            return (axum::http::StatusCode::NOT_FOUND, Json(e));
        }
        let input: Value = serde_json::from_str(v["input"].as_str().unwrap()).unwrap();
        let mut all = input["texts"].as_array().unwrap().clone();
        for t in &mut all {
            let text = t["text"].as_str().unwrap().to_uppercase().replace("<T", "<t");
            t["text"] = text.replace("</T", "</t").into();
        }
        // The first time, one is missing.
        if v["model"] == "lazy" && all.len() > 1 {
            all.pop();
        }
        let content = match v["model"].as_str().unwrap() {
            "shy" => json!({ "type": "refusal", "refusal": "no" }),
            _ => json!({ "type": "output_text", "text": json!({"translations": all}).to_string() }),
        };
        let status = if v["model"] == "short" { "incomplete" } else { "completed" };
        let output = json!([{ "type": "reasoning" }, { "type": "message", "content": [content] }]);
        (axum::http::StatusCode::OK, Json(json!({ "status": status, "output": output })))
    };
    let app = Router::new()
        .route("/v1/systemone", post(jev))
        .route("/v1/responses", post(openai))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (TranslationEndpoints { jev: url.clone(), openai: url }, seen)
}

/// Service with both keys, and a function to add messages to the inbox or to Sent.
async fn service(endpoints: TranslationEndpoints) -> Service {
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    svc.set_translation_endpoints(endpoints);
    enable(&svc, true);
    svc.set_translation_key(Provider::Jev, "jk").await.unwrap();
    svc.set_translation_key(Provider::OpenAi, " ok ").await.unwrap();
    svc
}

fn enable(svc: &Service, enabled: bool) {
    let translation = TranslationConfig { enabled, ..Default::default() };
    svc.set_settings(&Config { translation, ..Default::default() });
}

fn add(svc: &Service, role: FolderRole, text: Option<&str>, html: Option<&str>, raw: &str) -> i64 {
    let mut store = svc.store();
    let account = match store.accounts().unwrap().first() {
        Some(a) => a.id,
        None => {
            let server =
                |port| json!({ "host": "h", "port": port, "security": "tls", "username": "u" });
            let new = json!({ "display_name": "x", "email": "x@example.com",
                "imap": server(993), "smtp": server(465) });
            store.create_account(&serde_json::from_value(new).unwrap()).unwrap().id
        }
    };
    let folder = store.upsert_folder(account, &format!("{role:?}"), "x", Some(role)).unwrap();
    let m = NewMessage {
        uid: 1,
        message_id: None,
        in_reply_to: None,
        references: vec![],
        subject: "Rechnung".into(),
        from: None,
        to: vec![],
        cc: vec![],
        date: chrono::Utc::now(),
        flags: Flags::default(),
        size: 0,
        body_text: text.map(str::to_string),
        body_html: html.map(str::to_string),
        raw: Some(raw.as_bytes().to_vec()),
        attachments: vec![],
        keywords: vec![],
    };
    store.upsert_message(folder, &m).unwrap()
}

const TEXT: &str = "Guten Tag, anbei die Rechnung für Dezember.\n";

#[tokio::test]
async fn language_of_a_message() {
    let (endpoints, seen) = servers("de").await;
    let svc = service(endpoints).await;
    let id = add(&svc, FolderRole::Inbox, Some(TEXT), None, "");
    let found = svc.message_language(id).await.unwrap().unwrap();
    assert_eq!((found.language.as_str(), found.foreign), ("de", true));
    // It is not asked again.
    svc.message_language(id).await.unwrap();
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let (key, v) = &seen[0];
        assert_eq!((key.as_str(), &v["model"]), ("Bearer jk", &json!("jev-latest")));
        assert_eq!(v["state"]["message"], format!("Rechnung\n{}", TEXT.trim()));
        let options = v["questions"]["language"]["criteria"].as_object().unwrap();
        assert!(options.contains_key("es") && options.contains_key("none"));
    }

    enable(&svc, false);
    assert_eq!(svc.message_language(id).await.unwrap(), None);
    assert!(matches!(svc.translate_message(id, None).await, Err(Error::Action(_))));
    assert_eq!(seen.lock().unwrap().len(), 1, "nothing is sent if it is off");
    assert!(svc.message_language(999).await.is_err());
}

#[tokio::test]
async fn own_and_encrypted_messages_are_not_sent() {
    let (endpoints, seen) = servers("de").await;
    let svc = service(endpoints).await;
    let encrypted = "Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; \
        boundary=x\r\n\r\n";
    for id in [
        add(&svc, FolderRole::Sent, Some(TEXT), None, ""),
        add(&svc, FolderRole::Drafts, Some(TEXT), None, ""),
        add(&svc, FolderRole::Inbox, Some(TEXT), None, encrypted),
    ] {
        assert_eq!(svc.message_language(id).await.unwrap(), None);
        assert!(matches!(svc.translate_message(id, None).await, Err(Error::Action(_))));
    }
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn foreign_or_not() {
    let is = |choice: &str, own: f64, language: &str| {
        let probabilities = HashMap::from([(base(language).to_string(), own)]);
        let answer = JevChoice { choice: choice.into(), probabilities };
        detected(&answer, language).map(|d| d.foreign)
    };
    assert_eq!(is("es", 0.9, "es"), Some(false));
    assert_eq!(is("pt", 0.9, "pt_BR"), Some(false));
    assert_eq!(is("no", 0.9, "nb"), Some(false));
    assert_eq!(is("ca", 0.3, "es"), Some(true));
    assert_eq!(is("other", 0.0, "es"), Some(true));
    assert_eq!(is("none", 0.0, "es"), None);
}

#[tokio::test]
async fn translates_html_and_text() {
    let (endpoints, seen) = servers("de").await;
    let svc = service(endpoints).await;
    let html = "<p>Guten <b>Tag</b></p><img src=\"cid:x\"><p>Danke &amp; bis bald</p>";
    let id = add(&svc, FolderRole::Inbox, Some(TEXT), Some(html), "");
    let t = svc.translate_message(id, None).await.unwrap();
    assert_eq!((t.subject.as_str(), t.model.as_str()), ("RECHNUNG", "gpt-6-luna"));
    assert_eq!(
        t.html.as_deref(),
        Some("<p>GUTEN <b>TAG</b></p><img src=\"cid:x\"><p>DANKE &AMP; BIS BALD</p>")
    );
    assert_eq!(t.text, None);
    assert_eq!(svc.translate_message(id, None).await.unwrap(), t);
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "the second time it is remembered");
        assert_eq!((seen[0].0.as_str(), &seen[0].1["store"]), ("Bearer ok", &json!(false)));
    }

    let mut c = svc.settings();
    c.reading.prefer_html = false;
    svc.set_settings(&c);
    let t = svc.translate_message(id, Some("old")).await.unwrap();
    assert_eq!(t.text.unwrap(), TEXT.to_uppercase());
    assert_eq!((t.html, t.model.as_str()), (None, "old"));
}

#[tokio::test]
async fn asks_again_for_what_is_missing() {
    let (endpoints, seen) = servers("de").await;
    let svc = service(endpoints).await;
    let id = add(&svc, FolderRole::Inbox, Some(TEXT), None, "");
    let t = svc.translate_message(id, Some("lazy")).await.unwrap();
    assert_eq!(t.text.unwrap(), TEXT.to_uppercase());
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_long_message_goes_in_parts() {
    let (endpoints, seen) = servers("de").await;
    let svc = service(endpoints).await;
    let text = |n: usize| (0..n).map(|i| format!("Absatz {i} {}\n\n", "wort ".repeat(100)));
    let long: String = text(40).collect();
    let id = add(&svc, FolderRole::Inbox, Some(&long), None, "");
    let t = svc.translate_message(id, None).await.unwrap();
    assert_eq!(t.text.unwrap(), long.to_uppercase());
    assert!(seen.lock().unwrap().len() > 2);
    let id = add(&svc, FolderRole::Inbox, Some(&text(500).collect::<String>()), None, "");
    assert!(matches!(svc.translate_message(id, None).await, Err(Error::Action(_))));
}

#[tokio::test]
async fn errors_are_explained() {
    let (endpoints, _) = servers("de").await;
    let svc = service(endpoints).await;
    let id = add(&svc, FolderRole::Inbox, Some(TEXT), None, "");
    for model in ["unknown", "shy", "short"] {
        let e = svc.translate_message(id, Some(model)).await.unwrap_err();
        assert!(matches!(&e, Error::Translation(m) if m.contains("OpenAI")), "{model}: {e}");
    }
    svc.set_translation_key(Provider::OpenAi, "").await.unwrap();
    assert!(!svc.has_translation_key(Provider::OpenAi).await.unwrap());
    let e = svc.translate_message(id, None).await.unwrap_err();
    assert!(matches!(&e, Error::Action(m) if m.contains("OpenAI")), "{e}");
    let r = svc.test_translation(Provider::OpenAi, Some("k"), "../files").await;
    assert!(matches!(r, Err(Error::Action(_))));
}
