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
