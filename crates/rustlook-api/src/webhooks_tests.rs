// SPDX-License-Identifier: GPL-3.0-or-later
use crate::router;
use crate::tests::{get, send, state};
use axum::http::StatusCode;
use serde_json::json;

#[tokio::test]
async fn webhooks() {
    let st = state(false);
    let app = router(st.clone());
    let url = "/v1/webhooks";
    // Nothing listens there.
    let new = json!({"url": "http://127.0.0.1:1/x?key=k", "events": ["event.created"]});
    let (s, v) = send(app.clone(), "POST", url, None, Some(new.clone())).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert!(v["secret"].as_str().unwrap().starts_with("whsec_"));
    assert_eq!((&v["detail"], &v["enabled"]), (&json!("minimal"), &json!(true)));
    let one = format!("{url}/{}", v["id"]);

    let (_, all) = get(app.clone(), url, None).await;
    assert_eq!(all.as_array().unwrap().len(), 1);
    assert!(all[0].get("secret").is_none());

    let mut change = new.clone();
    change["accounts"] = json!({"mail": [1]});
    change["detail"] = json!("full");
    let (s, v) = send(app.clone(), "PUT", &one, None, Some(change.clone())).await;
    assert_eq!((s, &v["accounts"]), (StatusCode::OK, &json!({"mail": [1], "dav": []})));
    // What is read can be sent back.
    let (_, mut v) = get(app.clone(), &one, None).await;
    for answer_only in ["id", "pending", "last_attempt"] {
        v.as_object_mut().unwrap().remove(answer_only);
    }
    assert_eq!(send(app.clone(), "PUT", &one, None, Some(v)).await.0, StatusCode::OK);

    let (s, v) = send(app.clone(), "POST", &format!("{one}/test"), None, None).await;
    assert_eq!((s, &v["ok"], &v["status"]), (StatusCode::OK, &json!(false), &json!(null)));
    assert!(!v.to_string().contains("key=k"));
    assert_eq!(get(app.clone(), &one, None).await.1["last_attempt"]["event"], "webhook.test");

    for (key, value) in [
        ("url", json!("http://example.com/x")),
        ("events", json!(["mail.unknown"])),
        ("events", json!([])),
        ("accounts", json!({"mail": [99]})),
    ] {
        let mut bad = new.clone();
        bad[key] = value;
        let (s, v) = send(app.clone(), "POST", url, None, Some(bad)).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{key}: {v}");
    }
    let (s, _) = send(app.clone(), "POST", url, None, Some(json!({"events": []}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(send(app.clone(), "DELETE", &one, None, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(send(app.clone(), "DELETE", &one, None, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(app, &one, None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn revoking_a_token_stops_its_webhooks() {
    let st = state(false);
    let app = router(st.clone());
    let url = "/v1/webhooks";
    let other = st.service.create_api_token("otro").unwrap();
    let new = json!({"url": "https://example.com", "events": ["event.created"]});
    // Without a token, with it, and one of the user that it changes later.
    for token in [None, Some("t0k3n"), None] {
        let (s, _) = send(app.clone(), "POST", url, token, Some(new.clone())).await;
        assert_eq!(s, StatusCode::CREATED);
    }
    for token in ["t0k3n", other.as_str()] {
        let r = send(app.clone(), "PUT", "/v1/webhooks/3", Some(token), Some(new.clone())).await;
        assert_eq!(r.0, StatusCode::OK);
    }
    assert_eq!(
        send(app.clone(), "DELETE", "/v1/tokens/1", None, None).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, all) = get(app.clone(), url, None).await;
    let on: Vec<_> = all.as_array().unwrap().iter().map(|w| w["enabled"].clone()).collect();
    assert_eq!(on, [true, false, false]);
    // The user can turn it on again.
    let r = send(app, "PUT", "/v1/webhooks/2", None, Some(new)).await;
    assert_eq!(r.1["enabled"], true);
}
