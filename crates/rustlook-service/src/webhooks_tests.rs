// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use axum::http::{HeaderMap, StatusCode};
use rustlook_core::{NewEvent, WebhookDetail};
use serde_json::Value;
use std::sync::atomic::{AtomicU16, Ordering};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

fn service() -> Arc<Service> {
    let secrets = Arc::new(rustlook_secrets::MemorySecrets::default());
    Arc::new(Service::in_memory(secrets).unwrap())
}

fn hook(url: &str, events: &[&str]) -> NewWebhook {
    NewWebhook {
        name: "Prueba".into(),
        url: url.into(),
        enabled: true,
        events: events.iter().map(|e| e.to_string()).collect(),
        accounts: None,
        detail: WebhookDetail::Summary,
    }
}

type Request = (HeaderMap, String);

/// Web server that keeps what it receives and answers with `status`.
async fn server(status: Arc<AtomicU16>) -> (String, UnboundedReceiver<Request>) {
    let (tx, rx) = unbounded_channel();
    let handler = move |headers: HeaderMap, body: String| async move {
        tx.send((headers, body)).unwrap();
        (StatusCode::from_u16(status.load(Ordering::Relaxed)).unwrap(), [("location", "/otra")])
    };
    let app = axum::Router::new().route("/hook", axum::routing::post(handler));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, rx)
}

async fn next(rx: &mut UnboundedReceiver<Request>) -> (HeaderMap, Value) {
    let wait = std::time::Duration::from_secs(5);
    let (headers, body) = tokio::time::timeout(wait, rx.recv()).await.unwrap().unwrap();
    (headers, serde_json::from_str(&body).unwrap())
}

/// Waits until the attempt has been noted down.
async fn settled(svc: &Service, id: i64, done: impl Fn(&Webhook) -> bool) -> Webhook {
    for _ in 0..200 {
        let w = svc.store().webhook(id).unwrap();
        if done(&w) {
            return w;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("nothing changed: {:?}", svc.store().webhook(id));
}

fn add_event(svc: &Service) -> rustlook_core::Event {
    let start = Utc::now() + Duration::minutes(10);
    let new = NewEvent {
        calendar_id: svc.store().calendars().unwrap()[0].id,
        uid: String::new(),
        summary: "Reunión".into(),
        description: String::new(),
        location: String::new(),
        start,
        end: start + Duration::hours(1),
        all_day: false,
        rrule: None,
        reminder: Default::default(),
    };
    svc.store().add_event(&new).unwrap()
}

/// The example of the Standard Webhooks specification.
#[test]
fn signs_like_the_standard() {
    let body = r#"{"test": 2432232314}"#;
    let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    assert_eq!(
        signature(secret, "msg_p5jXN8AQM9LWM0D4loKWxJek", 1614265330, body),
        "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE="
    );
}

#[test]
fn addresses() {
    for ok in [
        "https://example.com/x?key=1",
        "http://localhost:5678/webhook/1",
        "http://192.168.1.10/x",
        "http://nas:8080/x",
        "http://n8n.lan/x",
        "http://[::1]/x",
    ] {
        assert!(check_url(ok).is_ok(), "{ok}");
    }
    for bad in ["http://example.com/x", "http://93.184.216.34/", "ftp://nas/x", "nas/x", ""] {
        assert!(check_url(bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn events_arrive_signed_and_in_order() {
    let svc = service();
    let (url, mut rx) = server(Arc::new(AtomicU16::new(204))).await;
    let events = ["app.started", "event.created", "event.reminder", "app.stopped"];
    let (w, secret) = svc.add_webhook(hook(&url, &events), None).unwrap();
    let worker = tokio::spawn(svc.clone().run_webhooks());
    let (headers, body) = next(&mut rx).await;
    assert_eq!(body["type"], "app.started");
    assert_eq!(body["data"]["version"], env!("CARGO_PKG_VERSION"));
    let get = |name: &str| headers[name].to_str().unwrap();
    let at: i64 = get("webhook-timestamp").parse().unwrap();
    assert_eq!(get("content-type"), "application/json");

    // Causing the event does not wait for anything, and it goes out at once.
    let id = add_event(&svc).id;
    let (h2, body) = next(&mut rx).await;
    assert_eq!((&body["type"], &body["data"]["id"]), (&json!("event.created"), &json!(id)));
    assert_ne!(h2["webhook-id"], headers["webhook-id"]);
    assert_eq!(svc.take_due_reminders(Utc::now()).unwrap().len(), 1);
    assert_eq!(next(&mut rx).await.1["type"], "event.reminder");
    svc.stop_webhooks().await;
    assert_eq!(next(&mut rx).await.1["type"], "app.stopped");
    let w = settled(&svc, w.id, |w| w.pending == 0).await;
    let last = w.last_attempt.unwrap();
    assert_eq!((last.ok, last.status, last.event.as_str()), (true, Some(204), "app.stopped"));
    worker.abort();

    let (url, mut rx) = server(Arc::new(AtomicU16::new(200))).await;
    svc.update_webhook(w.id, hook(&url, &events), None).unwrap();
    assert!(svc.test_webhook(w.id).await.unwrap().ok);
    let (headers, body) = rx.recv().await.unwrap();
    let get = |name: &str| headers[name].to_str().unwrap();
    let ts = get("webhook-timestamp").parse().unwrap();
    assert!(ts >= at);
    assert_eq!(get("webhook-signature"), signature(&secret, get("webhook-id"), ts, &body));
}

#[tokio::test]
async fn failures_wait_and_are_sent_later() {
    let svc = service();
    let status = Arc::new(AtomicU16::new(302));
    let (url, mut rx) = server(status.clone()).await;
    let (w, _) = svc.add_webhook(hook(&url, &["event.created"]), None).unwrap();
    let worker = tokio::spawn(svc.clone().run_webhooks());
    add_event(&svc);
    let (headers, _) = next(&mut rx).await;
    let failed = settled(&svc, w.id, |w| w.last_attempt.is_some()).await;
    let last = failed.last_attempt.unwrap();
    assert_eq!((last.ok, last.status, failed.pending), (false, Some(302), 1));
    // Not again until its time comes, and then with the same id.
    let brief = std::time::Duration::from_millis(200);
    assert!(tokio::time::timeout(brief, rx.recv()).await.is_err());
    status.store(200, Ordering::Relaxed);
    svc.update_webhook(w.id, hook(&url, &["event.created"]), None).unwrap();
    assert_eq!(next(&mut rx).await.0["webhook-id"], headers["webhook-id"]);
    settled(&svc, w.id, |w| w.pending == 0).await;

    // The receiver does not want any more.
    status.store(410, Ordering::Relaxed);
    add_event(&svc);
    let off = settled(&svc, w.id, |w| !w.webhook.enabled).await;
    assert_eq!(off.pending, 0);
    worker.abort();
}

#[tokio::test]
async fn gives_up_in_the_end() {
    let svc = service();
    let (w, _) = svc.add_webhook(hook("http://127.0.0.1:1/x", &["event.created"]), None).unwrap();
    add_event(&svc);
    for _ in RETRIES {
        // As if its time had come.
        let same = svc.store().webhook(w.id).unwrap().webhook;
        svc.update_webhook(w.id, same, None).unwrap();
        svc.send_webhook_queue(w.id).await.unwrap();
        assert_eq!(svc.store().webhook(w.id).unwrap().pending, 1);
    }
    let same = svc.store().webhook(w.id).unwrap().webhook;
    svc.update_webhook(w.id, same, None).unwrap();
    svc.send_webhook_queue(w.id).await.unwrap();
    let w = svc.store().webhook(w.id).unwrap();
    assert_eq!(w.pending, 0);
    let error = w.last_attempt.unwrap().error.unwrap();
    assert!(!error.contains("127.0.0.1"), "{error}");
}

#[tokio::test]
async fn a_failing_account_is_reported_once() {
    let svc = service();
    let types = ["sync.failed", "sync.recovered"];
    let (w, _) = svc.add_webhook(hook("https://example.com", &types), None).unwrap();
    let from =
        WebhookSource::Dav(svc.store().add_dav_account("Nube", "https://x", "u").unwrap().id);
    let fail = || Err::<(), _>(Error::Action("sin red".into()));
    let pending = || svc.store().webhook(w.id).unwrap().pending;
    svc.webhook_sync_result(from, &Ok(()));
    assert_eq!(pending(), 0);
    svc.webhook_sync_result(from, &fail());
    svc.webhook_sync_result(from, &fail());
    assert_eq!(pending(), 1);
    svc.webhook_sync_result(from, &Ok(()));
    svc.webhook_sync_result(from, &Ok(()));
    assert_eq!(pending(), 2);
}
