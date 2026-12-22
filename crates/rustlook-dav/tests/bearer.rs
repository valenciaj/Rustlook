// SPDX-License-Identifier: GPL-3.0-or-later
//! The OAuth token goes in `Authorization: Bearer`.

use axum::{Router, http::HeaderMap, http::StatusCode, routing::delete};
use rustlook_dav::{Auth, Client, Error};

#[tokio::test]
async fn sends_bearer_token() {
    let app = Router::new().route(
        "/c/x.ics",
        delete(|h: HeaderMap| async move {
            match h.get("authorization").and_then(|v| v.to_str().ok()) {
                Some("Bearer tok") => StatusCode::NO_CONTENT,
                _ => StatusCode::UNAUTHORIZED,
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let ok = Client::with_auth(&base, Auth::Bearer("tok".into())).unwrap();
    ok.delete("c/x.ics", None).await.unwrap();
    let bad = Client::with_auth(&base, Auth::Bearer("otro".into())).unwrap();
    assert!(matches!(bad.delete("c/x.ics", None).await, Err(Error::Auth)));
    assert_eq!(format!("{:?}", Auth::Bearer("secreto".into())), "Bearer(…)");
}
