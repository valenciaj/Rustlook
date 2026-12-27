// SPDX-License-Identifier: GPL-3.0-or-later
use crate::router;
use crate::tests::{get, send, state};
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use rustlook_core::{Address, AttachmentData, FolderRole, NewMessage};
use serde_json::json;
use tower::ServiceExt;

const RAW: &str = "From: pepe@example.org\r\nTo: ventas@example.com, otro@example.org\r\n\
    Reply-To: lista@example.org\r\nSubject: Oferta\r\nMessage-ID: <1@x>\r\n\r\nHola\r\n";

fn message(raw: Option<&str>) -> NewMessage {
    NewMessage {
        uid: 7,
        message_id: Some("<1@x>".into()),
        in_reply_to: None,
        references: vec![],
        subject: "Oferta".into(),
        from: Some(Address { name: None, email: "pepe@example.org".into() }),
        to: ["ventas@example.com", "otro@example.org"]
            .map(|e| Address { name: None, email: e.into() })
            .into(),
        cc: vec![],
        date: chrono::Utc::now(),
        flags: Default::default(),
        size: 10,
        body_text: Some("Hola".into()),
        body_html: None,
        raw: raw.map(|r| r.as_bytes().to_vec()),
        attachments: vec![AttachmentData {
            filename: Some("a.txt".into()),
            content_type: "text/plain".into(),
            content_id: None,
            data: b"abc".to_vec(),
        }],
        keywords: vec![],
    }
}

#[tokio::test]
async fn reply_forward_and_draft_ready_to_edit() {
    let st = state(false);
    let (received, formatted, draft) = {
        let mut s = st.service.store();
        let alias = Address { name: None, email: "ventas@example.com".into() };
        s.set_aliases(1, &[alias]).unwrap();
        let received = s.upsert_message(1, &message(Some(RAW))).unwrap();
        let drafts = s.upsert_folder(1, "Drafts", "Drafts", Some(FolderRole::Drafts)).unwrap();
        let html = NewMessage {
            uid: 8,
            message_id: Some("<2@x>".into()),
            body_html: Some("<b>Hola</b><script>x</script>".into()),
            ..message(Some(RAW))
        };
        let formatted = s.upsert_message(1, &html).unwrap();
        (received, formatted, s.upsert_message(drafts, &message(None)).unwrap())
    };
    let app = router(st);
    let (s, v) = get(app.clone(), "/v1/accounts/1/senders", None).await;
    assert_eq!((s, v[1]["email"].as_str()), (StatusCode::OK, Some("ventas@example.com")));

    let url = format!("/v1/messages/{received}");
    let (s, v) = get(app.clone(), &format!("{url}/reply"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!((v["account_id"].as_i64(), v["reply_to_checked"].as_bool()), (Some(1), Some(true)));
    let m = &v["message"];
    assert_eq!(m["to"], json!([{"name": null, "email": "lista@example.org"}]));
    assert_eq!(
        (m["from"].as_str(), m["in_reply_to"].as_str()),
        (Some("ventas@example.com"), Some("<1@x>"))
    );
    assert!(m["body_text"].as_str().unwrap().contains("> Hola"), "{m}");
    // What is prepared can be sent as it is: here, to be checked.
    let (s, c) =
        send(app.clone(), "POST", "/v1/accounts/1/check-message", None, Some(m.clone())).await;
    assert_eq!((s, &c["forgotten_attachment"]), (StatusCode::OK, &json!(null)));
    let (_, v) = get(app.clone(), &format!("{url}/reply?all=true"), None).await;
    assert!(v["message"].to_string().contains("otro@example.org"));

    // The HTML version, only if asked for and if the original has one.
    assert_eq!(v["message"]["body_html"], json!(null));
    for (what, id, has) in
        [("reply", formatted, true), ("forward", formatted, true), ("reply", received, false)]
    {
        let (_, v) = get(app.clone(), &format!("/v1/messages/{id}/{what}?html=true"), None).await;
        let html = v["message"]["body_html"].as_str().unwrap_or_default();
        assert_eq!(html.contains("<b>Hola</b>"), has, "{what}: {v}");
        assert!(!html.contains("script"), "{html}");
        assert!(v["message"]["body_text"].as_str().unwrap().contains("Hola"));
    }

    let (s, v) = get(app.clone(), &format!("{url}/forward"), None).await;
    assert_eq!(
        (s, v["message"]["attachments"][0]["data"].as_str()),
        (StatusCode::OK, Some("YWJj"))
    );
    let (s, v) = get(app.clone(), &format!("/v1/messages/{draft}/draft"), None).await;
    assert_eq!((s, v["draft_id"].as_str()), (StatusCode::OK, Some("<1@x>")));
    assert_eq!(v["message"]["from"], json!(null));

    let req = Request::get(format!("{url}/source")).body(Body::empty()).unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.headers()["content-type"], "message/rfc822");
    assert_eq!(to_bytes(res.into_body(), usize::MAX).await.unwrap(), RAW.as_bytes());

    for what in ["reply", "forward", "draft", "source"] {
        let (s, _) = get(app.clone(), &format!("/v1/messages/99/{what}"), None).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{what}");
    }
}

#[tokio::test]
async fn warnings_before_sending() {
    let app = router(state(false));
    let url = "/v1/accounts/1/check-message";
    let mut m = json!({
        "to": [{"name": null, "email": "a@b.es"}], "subject": "Hola",
        "body_text": "Te mando el informe adjunto.", "security": {"encrypt": true}
    });
    let (s, v) = send(app.clone(), "POST", url, None, Some(m.clone())).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v, json!({"forgotten_attachment": "adjunto", "missing_keys": ["a@b.es"]}));
    m["security"] = json!({});
    m["attachments"] =
        json!([{"filename": "i.pdf", "content_type": "application/pdf", "data": "YWJj"}]);
    let (_, v) = send(app.clone(), "POST", url, None, Some(m.clone())).await;
    assert_eq!(v, json!({"forgotten_attachment": null, "missing_keys": []}));
    let (s, _) = send(app, "POST", "/v1/accounts/9/check-message", None, Some(m)).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn spelling() {
    let st = state(false);
    let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    st.service.set_spelling_sources(vec![data], vec!["es_ES".into()]);
    let app = router(st);
    let (s, v) = get(app.clone(), "/v1/spelling/dictionaries", None).await;
    assert_eq!(s, StatusCode::OK);
    let in_use: Vec<_> = v.as_array().unwrap().iter().filter(|d| d["in_use"] == true).collect();
    assert_eq!((in_use.len(), in_use[0]["code"].as_str()), (1, Some("es_ES")));

    let url = "/v1/spelling/check";
    let (s, v) =
        send(app.clone(), "POST", url, None, Some(json!({"text": "¿Hay reunion hoy?"}))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!((v[0]["word"].as_str(), v[0]["start"].as_i64()), (Some("reunion"), Some(5)));
    assert!(v[0]["suggestions"].as_array().unwrap().contains(&json!("reunión")));
    let bad = json!({"text": "x", "languages": ["xx_XX"]});
    let (s, _) = send(app, "POST", url, None, Some(bad)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn what_deleting_would_do() {
    let app = router(state(false));
    let url = "/v1/messages/batch/deletion";
    // The test account has no Trash.
    let (s, v) = send(app.clone(), "POST", url, None, Some(json!({"ids": [1]}))).await;
    assert_eq!((s, v), (StatusCode::OK, json!({"forever": 1})));
    let (s, _) = send(app.clone(), "POST", url, None, Some(json!({"ids": [99]}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = get(app, "/v1/folders/99/deletion", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn mailto_links() {
    let app = router(state(false));
    let link = json!({"link": "mailto:a@b.es?subject=Hola%20Ana&attach=/etc/passwd"});
    let (s, v) = send(app.clone(), "POST", "/v1/mailto", None, Some(link)).await;
    assert_eq!((s, v["subject"].as_str()), (StatusCode::OK, Some("Hola Ana")));
    assert_eq!((&v["to"][0]["email"], &v["attachments"]), (&json!("a@b.es"), &json!([])));
    let (s, _) = send(app, "POST", "/v1/mailto", None, Some(json!({"link": "https://x"}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}
