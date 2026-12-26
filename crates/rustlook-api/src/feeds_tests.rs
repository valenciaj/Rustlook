use super::*;
use crate::router;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use rustlook_service::Service;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn call(st: &AppState, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(j) => {
            req = req.header("content-type", "application/json");
            Body::from(j.to_string())
        }
        None => Body::empty(),
    };
    let res = router(st.clone()).oneshot(req.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes)
            .unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into())),
    )
}

#[tokio::test]
async fn subscribe_and_refresh() {
    let rss = r#"<rss version="2.0"><channel><title>Blog</title>
        <item><title>Uno</title><guid>1</guid></item></channel></rss>"#;
    let get = move || async move { ([("content-type", "application/rss+xml")], rss) };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/rss", l.local_addr().unwrap());
    let app = axum::Router::new().route("/rss", axum::routing::get(get));
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let service = Service::in_memory(Arc::new(rustlook_secrets::MemorySecrets::default())).unwrap();
    let st = AppState { service: Arc::new(service), require_token: false };

    let (s, feed) = call(&st, "POST", "/v1/feeds", Some(json!({"url": url}))).await;
    assert_eq!((s, feed["unread"].as_i64()), (StatusCode::CREATED, Some(1)), "{feed}");
    let path = format!("/v1/feeds/{}", feed["id"]);
    assert_eq!(call(&st, "GET", &path, None).await, (StatusCode::OK, feed));
    let (s, v) = call(&st, "POST", &format!("{path}/refresh"), None).await;
    assert_eq!((s, v["new_items"].as_i64()), (StatusCode::OK, Some(0)));
    let (s, v) = call(&st, "POST", "/v1/feeds/refresh", None).await;
    assert_eq!((s, v.as_array().unwrap().len()), (StatusCode::OK, 1));
    let (s, v) = call(&st, "POST", &format!("{path}/read"), None).await;
    assert_eq!((s, v["marked"].as_i64()), (StatusCode::OK, Some(1)));
}

#[tokio::test]
async fn feeds_endpoints() {
    let service = Service::in_memory(Arc::new(rustlook_secrets::MemorySecrets::default())).unwrap();
    let st = AppState { service: Arc::new(service), require_token: false };

    // Import OPML (raw text) and see the feeds.
    let opml = r#"<opml version="2.0"><body><outline text="Tec">
        <outline text="Uno" xmlUrl="https://uno.example/rss"/></outline>
        <outline text="Mal" xmlUrl="javascript:alert(1)"/></body></opml>"#;
    let req = Request::post("/v1/feeds/opml").body(Body::from(opml)).unwrap();
    let res = router(st.clone()).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!((v["added"].as_u64(), v["invalid"].as_array().unwrap().len()), (Some(1), 1));

    let (s, v) = call(&st, "GET", "/v1/feeds", None).await;
    assert_eq!(s, StatusCode::OK);
    let id = v[0]["id"].as_i64().unwrap();
    assert_eq!((v[0]["title"].as_str(), v[0]["folder"].as_str()), (Some("Uno"), Some("Tec")));

    // Items (inserted by the service as if they had been downloaded).
    let item = |g: &str| rustlook_store::NewFeedItem {
        guid: g.into(),
        title: format!("Noticia {g}"),
        link: None,
        author: None,
        published: None,
        content: format!("<p>{g}</p>"),
    };
    st.service
        .store()
        .save_feed_fetch(id, &Default::default(), &[item("a"), item("b")], chrono::Utc::now())
        .unwrap();
    let (_, v) = call(&st, "GET", &format!("/v1/feeds/{id}/items?filter=unread"), None).await;
    assert_eq!(v.as_array().unwrap().len(), 2);
    let iid = v[0]["id"].as_i64().unwrap();
    let (s, v) = call(&st, "GET", &format!("/v1/feed-items/{iid}"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["content"].as_str().unwrap().starts_with("<p>"));
    let (_, v) = call(
        &st,
        "PATCH",
        &format!("/v1/feed-items/{iid}"),
        Some(json!({"is_starred": true, "is_read": true})),
    )
    .await;
    assert_eq!((v["is_starred"].as_bool(), v["is_read"].as_bool()), (Some(true), Some(true)));
    let (_, v) = call(&st, "GET", "/v1/feed-items?filter=starred", None).await;
    assert_eq!(v.as_array().unwrap().len(), 1);
    let (_, v) = call(&st, "POST", "/v1/feeds/read", None).await;
    assert_eq!(v["marked"], 1);
    assert_eq!(
        call(&st, "DELETE", &format!("/v1/feed-items/{iid}"), None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&st, "GET", &format!("/v1/feed-items/{iid}"), None).await.0,
        StatusCode::NOT_FOUND
    );

    // Change and export.
    let (s, v) = call(
        &st,
        "PATCH",
        &format!("/v1/feeds/{id}"),
        Some(json!({"title": "Propio", "paused": true})),
    )
    .await;
    assert_eq!(
        (s, v["title"].as_str(), v["paused"].as_bool()),
        (StatusCode::OK, Some("Propio"), Some(true))
    );
    let (s, _) =
        call(&st, "PATCH", &format!("/v1/feeds/{id}"), Some(json!({"url": "file:///x"}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, v) = call(&st, "GET", "/v1/feeds/opml", None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v.as_str().unwrap().contains("xmlUrl=\"https://uno.example/rss\""));
    let (s, _) = call(&st, "POST", "/v1/feeds", Some(json!({"url": "nada"}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(call(&st, "POST", "/v1/feeds", Some(json!({}))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        call(&st, "DELETE", &format!("/v1/feeds/{id}"), None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&st, "GET", &format!("/v1/feeds/{id}/items"), None).await.0,
        StatusCode::NOT_FOUND
    );
}
