use super::*;
use axum::{Router, extract::State, http::HeaderMap, response::IntoResponse, routing::get};
use rustlook_core::FeedFilter;
use rustlook_core::config::Config;
use rustlook_secrets::MemorySecrets;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Server {
    /// Versión del canal: 1 = dos noticias, 2 = tres.
    version: Arc<AtomicU32>,
    hits: Arc<AtomicU32>,
    ua: Arc<Mutex<String>>,
}

fn rss(version: u32) -> String {
    let mut items = String::new();
    for i in 1..=version + 1 {
        items += &format!(
            "<item><title>Noticia {i}</title><link>https://n.example/{i}</link><guid>n{i}</guid>\
             <pubDate>Fri, 1{i} Dec 2026 10:00:00 GMT</pubDate><description>Texto {i}</description></item>"
        );
    }
    format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>Canal</title>\
             <link>https://n.example/</link>{items}</channel></rss>"
    )
}

async fn feed(State(s): State<Server>, h: HeaderMap) -> impl IntoResponse {
    s.hits.fetch_add(1, Ordering::SeqCst);
    *s.ua.lock().unwrap() =
        h.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or_default().into();
    let v = s.version.load(Ordering::SeqCst);
    let etag = format!("\"v{v}\"");
    if h.get("if-none-match").and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        return (axum::http::StatusCode::NOT_MODIFIED, [("etag", etag)], String::new());
    }
    (axum::http::StatusCode::OK, [("etag", etag)], rss(v))
}

async fn start() -> (String, Server) {
    let s = Server::default();
    s.version.store(1, Ordering::SeqCst);
    let app = Router::new()
        .route("/feed.xml", get(feed))
        .route(
            "/blog",
            get(|| async {
                axum::response::Html(
                    "<html><head><link rel=\"alternate\" type=\"application/rss+xml\" \
                     href=\"/feed.xml\"></head><body>Blog</body></html>",
                )
            }),
        )
        .route("/nada", get(|| async { axum::response::Html("<html><body>hola</body></html>") }))
        .with_state(s.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (format!("http://{addr}"), s)
}

#[tokio::test]
async fn subscribe_discover_refresh_and_opml() {
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let (base, srv) = start().await;

    // Desde la página del blog: descubre el canal.
    let f = svc.subscribe_feed(&format!("{base}/blog"), Some("Blogs")).await.unwrap();
    assert_eq!(f.url, format!("{base}/feed.xml"));
    assert_eq!((f.title.as_str(), f.unread, f.folder.as_deref()), ("Canal", 2, Some("Blogs")));
    assert!(srv.ua.lock().unwrap().starts_with("Rustlook/"));
    let dup = svc.subscribe_feed(&format!("{base}/feed.xml"), None).await;
    assert!(matches!(dup, Err(Error::Store(rustlook_store::Error::Conflict(_)))), "{dup:?}");
    assert!(svc.subscribe_feed(&format!("{base}/nada"), None).await.is_err());
    assert!(svc.subscribe_feed("ftp://x", None).await.is_err());

    // Sin cambios: 304 gracias al ETag.
    let r = svc.refresh_feed(f.id).await.unwrap();
    assert!(r.not_modified && r.new_items == 0 && r.error.is_none(), "{r:?}");
    srv.version.store(2, Ordering::SeqCst);
    let r = svc.refresh_all_feeds().await.unwrap();
    assert_eq!(r[0].new_items, 1);
    assert_eq!(svc.store().feed(f.id).unwrap().unread, 3);

    // Solo se comprueba si le toca.
    let hits = srv.hits.load(Ordering::SeqCst);
    assert!(svc.refresh_due_feeds().await.unwrap().is_empty());
    svc.store()
        .update_feed(f.id, &rustlook_core::FeedUpdate { paused: Some(true), ..Default::default() })
        .unwrap();
    assert!(svc.refresh_due_feeds().await.unwrap().is_empty());
    assert_eq!(srv.hits.load(Ordering::SeqCst), hits);

    // Límite por canal.
    let mut cfg = Config::default();
    cfg.feeds.max_items = 2;
    svc.set_settings(&cfg);
    assert_eq!(svc.expire_feed_items().unwrap(), 1);
    let left = svc.store().feed_items(Some(f.id), FeedFilter::All, None, 10).unwrap();
    assert_eq!(
        left.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(),
        ["Noticia 3", "Noticia 2"]
    );

    // Errores: se apuntan en el canal.
    let bad = svc.store().add_feed(&format!("{base}/no-existe"), "", None).unwrap();
    let r = svc.refresh_feed(bad.id).await.unwrap();
    assert!(r.error.as_deref().unwrap().contains("404"), "{r:?}");
    assert!(svc.store().feed(bad.id).unwrap().last_error.is_some());

    // OPML.
    let opml = svc.export_opml().unwrap();
    assert!(opml.contains(&format!("{base}/feed.xml")) && opml.contains("Blogs"));
    let other = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let imp = other.import_opml(&opml).unwrap();
    assert_eq!((imp.added, imp.skipped), (2, 0));
    assert_eq!(other.import_opml(&opml).unwrap().skipped, 2);
    let r = other.refresh_due_feeds().await.unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(other.store().feeds().unwrap().iter().map(|f| f.total).sum::<u32>(), 3);
}
