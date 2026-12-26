// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole sign-in, with a fake provider and a "browser" that goes to the local port.

use crate::router;
use crate::tests::{get, send, state};
use axum::http::StatusCode;
use axum::{Json, Router, routing::post};
use rustlook_core::OAuthProvider;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const URL: &str = "/v1/oauth/sign-in";

async fn fake_provider() -> rustlook_oauth::Client {
    let token =
        || async { Json(json!({"access_token": "a", "refresh_token": "r", "expires_in": 3600})) };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let app = Router::new().route("/token", post(token));
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    rustlook_oauth::Client {
        client_id: "cid".into(),
        client_secret: None,
        auth_url: format!("http://{addr}/auth"),
        token_url: format!("http://{addr}/token"),
        scopes: vec![],
        extra: vec![],
        redirect_host: "127.0.0.1".into(),
        mail_scope: None,
    }
}

/// What the browser does once the user agrees (or not): goes back to Rustlook.
async fn come_back(url: &str, answer: &str) {
    let param = |name: &str| {
        let rest = url.split(&format!("{name}=")).nth(1).unwrap();
        rest.split('&').next().unwrap().to_string()
    };
    let port = param("redirect_uri").rsplit("%3A").next().unwrap().to_string();
    let mut sock = tokio::net::TcpStream::connect(format!("127.0.0.1:{port}")).await.unwrap();
    let req = format!("GET /?state={}&{answer} HTTP/1.1\r\n\r\n", param("state"));
    sock.write_all(req.as_bytes()).await.unwrap();
    let _ = sock.read_to_end(&mut Vec::new()).await;
}

async fn result(app: &Router) -> Value {
    for _ in 0..200 {
        let (s, v) = get(app.clone(), URL, None).await;
        assert_eq!(s, StatusCode::OK);
        if v["status"] != "pending" {
            return v;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the sign-in did not end");
}

#[tokio::test]
async fn adds_an_account_and_authorises_it_again() {
    let st = state(false);
    let app = router(st.clone());
    let start = async |b: Value| send(app.clone(), "POST", URL, None, Some(b)).await;
    let new = json!({"provider": "google", "email": "eva@gmail.com"});

    assert_eq!(get(app.clone(), URL, None).await.0, StatusCode::NOT_FOUND);
    let (_, v) = get(app.clone(), "/v1/oauth/providers", None).await;
    assert_eq!(v[0], json!({"provider": "google", "available": false}));
    assert_eq!(start(new.clone()).await.0, StatusCode::UNPROCESSABLE_ENTITY);

    st.service.set_oauth_client(OAuthProvider::Google, fake_provider().await);
    let (s, v) = start(new.clone()).await;
    assert_eq!((s, v["status"].as_str()), (StatusCode::ACCEPTED, Some("pending")));
    come_back(v["url"].as_str().unwrap(), "code=c").await;
    let v = result(&app).await;
    assert_eq!(
        (v["status"].as_str(), v["account"]["display_name"].as_str()),
        (Some("done"), Some("eva"))
    );
    assert_eq!(v["account"]["imap"]["host"], "imap.gmail.com");
    let id = v["account"]["id"].as_i64().unwrap();

    // Again, and this time the user does not agree.
    let (s, v) = start(json!({"account_id": id})).await;
    assert_eq!(s, StatusCode::ACCEPTED);
    come_back(v["url"].as_str().unwrap(), "error=access_denied").await;
    let v = result(&app).await;
    assert!(v["error"].as_str().unwrap().contains("access_denied"), "{v}");

    // A second one takes the place of the first, and it can be cancelled.
    start(new).await;
    let (_, second) = start(json!({"account_id": id})).await;
    assert_eq!(get(app.clone(), URL, None).await.1, second);
    assert_eq!(send(app.clone(), "DELETE", URL, None, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(send(app.clone(), "DELETE", URL, None, None).await.0, StatusCode::NOT_FOUND);

    // An account with a password, one that does not exist, and a bad address.
    assert_eq!(start(json!({"account_id": 1})).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(start(json!({"account_id": 99})).await.0, StatusCode::NOT_FOUND);
    let bad = json!({"provider": "google", "email": "eva"});
    assert_eq!(start(bad).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(start(json!({"provider": "yahoo"})).await.0, StatusCode::BAD_REQUEST);
}
