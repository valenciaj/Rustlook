// SPDX-License-Identifier: GPL-3.0-or-later
use crate::router;
use crate::tests::{get, send, state};
use axum::http::StatusCode;
use rustlook_core::NewSavedSearch;
use serde_json::{Value, json};

#[tokio::test]
async fn settings_change_and_are_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let st = state(false);
    st.service.set_config_file(path.clone());
    let app = router(st.clone());
    let url = "/v1/settings";
    let patch = async |p: Value| send(app.clone(), "PATCH", url, None, Some(p)).await;

    let (s, v) = get(app.clone(), url, None).await;
    assert_eq!((s, v["mail"]["sync_minutes"].as_i64()), (StatusCode::OK, Some(5)));

    // Only what is sent changes; out of range, the nearest value.
    let (s, v) = patch(json!({
        "mail": {"sync_minutes": 10}, "appearance": {"theme": "dark", "font_scale": 900},
        "keyboard": {"shortcuts": {"mail-reply": "<Control>r"}},
        "oauth": {"google": {"client_id": "id", "client_secret": "s3cr3t"}}
    }))
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (v["mail"]["sync_minutes"].as_i64(), v["mail"]["idle"].as_bool()),
        (Some(10), Some(true))
    );
    assert_eq!(
        (v["appearance"]["theme"].as_str(), v["appearance"]["font_scale"].as_i64()),
        (Some("dark"), Some(200))
    );
    // The secret is kept but never shown.
    assert!(!v.to_string().contains("s3cr3t"));
    assert_eq!(st.service.settings().oauth.google.client_secret, "s3cr3t");
    let saved = rustlook_service::config::load(&path).unwrap();
    assert_eq!(saved, st.service.settings());

    // What was read can be sent back as it is, and `null` restores the default value.
    let (s, _) = patch(v).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(st.service.settings(), saved);
    assert_eq!(st.service.change_settings(|c| Ok(c.clone())).unwrap(), saved);
    let req = json!({"mail": {"sync_minutes": 0}});
    assert_eq!(patch(req).await.0, StatusCode::OK);
    st.service.change_settings(|c| Ok(c.clone())).unwrap();
    assert_eq!(super::patched(&saved, &json!({"mail": null})).unwrap().mail.sync_minutes, 5);
}

#[tokio::test]
async fn settings_that_are_rejected() {
    let st = state(false);
    let app = router(st.clone());
    let before = st.service.settings();
    for (patch, status) in [
        (json!([1]), StatusCode::BAD_REQUEST),
        (json!({"mail": {"sync_minuts": 1}}), StatusCode::UNPROCESSABLE_ENTITY),
        (json!({"correo": {}}), StatusCode::UNPROCESSABLE_ENTITY),
        (json!({"mail": {"sync_minutes": "x"}}), StatusCode::UNPROCESSABLE_ENTITY),
        (json!({"appearance": {"theme": "pink"}}), StatusCode::UNPROCESSABLE_ENTITY),
        // The API cannot open itself to the network nor choose a program to run.
        (json!({"api": {"network": true}}), StatusCode::UNPROCESSABLE_ENTITY),
        (json!({"device_sync": {"folder": "/tmp"}}), StatusCode::UNPROCESSABLE_ENTITY),
        (
            json!({"mail": {"idle": false}, "import": {"readpst": "/tmp/x"}}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        let (s, v) = send(app.clone(), "PATCH", "/v1/settings", None, Some(patch.clone())).await;
        assert_eq!(s, status, "{patch}: {v}");
        assert!(v["error"].is_string());
    }
    assert_eq!(st.service.settings(), before);
}

#[tokio::test]
async fn tokens_are_listed_and_revoked() {
    let app = router(state(true));
    let (s, v) = get(app.clone(), "/v1/tokens", Some("t0k3n")).await;
    assert_eq!((s, v[0]["name"].as_str()), (StatusCode::OK, Some("test")));
    let url = format!("/v1/tokens/{}", v[0]["id"]);
    let (s, _) = send(app.clone(), "DELETE", "/v1/tokens/99", Some("t0k3n"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = send(app.clone(), "DELETE", &url, Some("t0k3n"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(get(app, "/v1/tokens", Some("t0k3n")).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unread_counts() {
    let st = state(false);
    let all = NewSavedSearch { name: "Todo".into(), criteria: Default::default() };
    let id = st.service.store().add_saved_search(&all).unwrap().id;
    let (s, v) = get(router(st), "/v1/unread", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v, json!({"inbox": 1, "snoozed": 0, "virtual_folders": [{"id": id, "unread": 1}]}));
}

/// Also those that axum answers on its own.
#[tokio::test]
async fn every_error_is_json() {
    let app = router(state(false));
    for (method, uri, status) in [
        ("GET", "/v1/nothing", StatusCode::NOT_FOUND),
        ("DELETE", "/v1/search", StatusCode::METHOD_NOT_ALLOWED),
        ("GET", "/v1/search", StatusCode::BAD_REQUEST),
        ("GET", "/v1/agenda?from=ayer&to=hoy", StatusCode::BAD_REQUEST),
    ] {
        let (s, v) = send(app.clone(), method, uri, None, None).await;
        assert_eq!(s, status, "{method} {uri}");
        assert!(v["error"].as_str().is_some_and(|e| !e.is_empty()), "{method} {uri}: {v}");
    }
}
