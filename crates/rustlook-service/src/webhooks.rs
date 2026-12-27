// SPDX-License-Identifier: GPL-3.0-or-later
//! Webhooks: sends a signed JSON to the chosen addresses when something happens.
//!
//! Events wait in the database (see `rustlook_store::webhooks`) and [`Service::run_webhooks`]
//! sends them in the background: whoever causes an event never waits for the network, and what
//! could not be sent goes out later, even after a restart. The format and the signature are those
//! of <https://www.standardwebhooks.com>.

use crate::unsubscribe::is_local;
use crate::{Error, Result, Service};
use base64::{Engine, prelude::BASE64_STANDARD};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use reqwest::{Url, header, redirect};
use rustlook_core::{NewMessage, NewWebhook, OutgoingMessage, Webhook, WebhookAttempt};
use rustlook_i18n::{tr, trf};
use rustlook_store::{WebhookData, WebhookSource};
use serde_json::json;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
/// How often it looks for tasks falling due, and for events queued by another process.
const TICK: std::time::Duration = std::time::Duration::from_secs(60);
/// Longest wait when quitting, so that the last events go out.
const QUIT: std::time::Duration = std::time::Duration::from_secs(3);
/// Minutes before each new attempt.
const RETRIES: [i64; 7] = [1, 5, 30, 2 * 60, 5 * 60, 10 * 60, 10 * 60];
/// After a failure, the other events for the same address wait this long.
const REST_SECONDS: i64 = 30;
/// What could not be sent in this time is discarded.
const KEEP_DAYS: i64 = 3;
const SECRET_PREFIX: &str = "whsec_";

#[derive(Default)]
pub(crate) struct State {
    pub wake: Arc<Notify>,
    /// Accounts whose last sync failed.
    failing: Mutex<HashSet<(bool, i64)>>,
}

fn invalid(message: String) -> Error {
    rustlook_core::Error::Invalid(message).into()
}

/// The data must not cross the internet unencrypted.
fn check_url(url: &str) -> Result<()> {
    let url = Url::parse(url).ok().filter(Url::has_host);
    let Some(url) = url.filter(|u| ["https", "http"].contains(&u.scheme())) else {
        return Err(invalid(tr("the address must start with https://").into()));
    };
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    let home = !host.contains(['.', ':'])
        || [".lan", ".home", ".internal", ".home.arpa"].iter().any(|s| host.ends_with(s));
    if url.scheme() == "http" && !home && !is_local(&url) {
        return Err(invalid(tr("http:// is only for the local network; use https://").into()));
    }
    Ok(())
}

fn signature(secret: &str, id: &str, timestamp: i64, body: &str) -> String {
    let encoded = secret.strip_prefix(SECRET_PREFIX).unwrap_or(secret);
    let key = BASE64_STANDARD.decode(encoded).unwrap_or_else(|_| secret.as_bytes().to_vec());
    let mut mac =
        Hmac::<sha2::Sha256>::new_from_slice(&key).expect("HMAC takes keys of any length");
    mac.update(format!("{id}.{timestamp}.{body}").as_bytes());
    format!("v1,{}", BASE64_STANDARD.encode(mac.finalize().into_bytes()))
}

/// The cause, which says more than "error sending request". Without the address, which often
/// contains a key.
fn describe(e: reqwest::Error) -> String {
    if e.is_timeout() {
        return tr("the server took too long to answer").into();
    }
    let e = e.without_url();
    let mut cause: &dyn std::error::Error = &e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    cause.to_string()
}

fn log<T>(what: &str, r: std::result::Result<T, impl std::fmt::Display>) {
    if let Err(e) = r {
        tracing::warn!(error = %e, "webhooks: {what}");
    }
}

// ---------- Settings ----------

impl Service {
    /// Creates a webhook. Also returns the key its messages are signed with. `token`: the API token
    /// it is done with, if any; revoking it stops the webhook.
    pub fn add_webhook(&self, new: NewWebhook, token: Option<i64>) -> Result<(Webhook, String)> {
        let new = new.checked()?;
        check_url(&new.url)?;
        let key = BASE64_STANDARD.encode(rustlook_secrets::generate_key()?);
        let secret = format!("{SECRET_PREFIX}{key}");
        Ok((self.store().add_webhook(&new, &secret, token)?, secret))
    }

    pub fn update_webhook(&self, id: i64, new: NewWebhook, token: Option<i64>) -> Result<Webhook> {
        let new = new.checked()?;
        check_url(&new.url)?;
        let w = self.store().update_webhook(id, &new, token)?;
        self.webhooks.wake.notify_one();
        Ok(w)
    }

    /// Sends a test event now, even if the webhook is off.
    pub async fn test_webhook(&self, id: i64) -> Result<WebhookAttempt> {
        let (w, secret) = {
            let store = self.store();
            (store.webhook(id)?, store.webhook_secret(id)?)
        };
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let event = "webhook.test";
        let body = json!({"type": event, "timestamp": now, "account": null, "data": {}});
        let message_id = format!("msg_{}", &rustlook_secrets::generate_key()?[..32]);
        let http = self.webhook_client()?;
        let attempt =
            post(&http, &w.webhook.url, &secret, &message_id, event, body.to_string()).await;
        self.store().set_webhook_attempt(id, &attempt)?;
        Ok(attempt)
    }
}

// ---------- Events ----------

impl Service {
    fn emit(&self, event: &str, from: WebhookSource, data: WebhookData) {
        log(event, self.store().emit_webhook(event, from, &data));
    }

    /// New mail in the inbox, spam aside.
    pub(crate) fn webhook_received(&self, arrived: &[(i64, NewMessage)]) {
        let store = self.store();
        for (id, _) in arrived {
            log("mail.received", store.emit_message_webhook("mail.received", *id));
        }
    }

    /// `raw`: the message as it was sent.
    pub(crate) fn webhook_sent(&self, account_id: i64, raw: &[u8]) {
        let m = rustlook_mail::parse::parse_message(0, Default::default(), 0, None, raw);
        let attachments: Vec<_> = m
            .attachments
            .iter()
            .map(|a| {
                json!({"filename": a.filename, "content_type": a.content_type,
                       "size": a.data.len()})
            })
            .collect();
        let data = WebhookData {
            minimal: json!({"message_id": m.message_id, "date": m.date}),
            summary: json!({"subject": m.subject, "from": m.from, "to": m.to, "cc": m.cc,
                            "attachments": attachments}),
            full: json!({"text": m.body_text}),
        };
        self.emit("mail.sent", WebhookSource::Mail(account_id), data);
    }

    /// A message that will not be tried again.
    pub(crate) fn webhook_send_failed(&self, account: i64, out: &OutgoingMessage, error: &str) {
        let data = WebhookData {
            summary: json!({"subject": out.subject, "to": out.to, "cc": out.cc, "error": error}),
            ..Default::default()
        };
        self.emit("mail.send_failed", WebhookSource::Mail(account), data);
    }

    /// Reports an account that stops syncing, or that syncs again; not every failure.
    pub(crate) fn webhook_sync_result<T>(&self, from: WebhookSource, r: &Result<T>) {
        let key = match from {
            WebhookSource::Mail(id) => (true, id),
            WebhookSource::Dav(id) => (false, id),
            WebhookSource::Local => return,
        };
        let changed = {
            let mut failing = self.webhooks.failing.lock().unwrap_or_else(|e| e.into_inner());
            match r {
                Ok(_) => failing.remove(&key),
                // It has just been removed.
                Err(Error::Store(rustlook_store::Error::NotFound)) => false,
                Err(_) => failing.insert(key),
            }
        };
        if !changed {
            return;
        }
        match r {
            Ok(_) => self.emit("sync.recovered", from, WebhookData::default()),
            Err(e) => {
                let summary = json!({"error": e.to_string()});
                let data = WebhookData { summary, ..Default::default() };
                self.emit("sync.failed", from, data);
            }
        }
    }

    fn webhook_app(&self, event: &str) {
        let minimal = json!({"version": env!("CARGO_PKG_VERSION")});
        self.emit(event, WebhookSource::Local, WebhookData { minimal, ..Default::default() });
    }

    fn webhook_tasks_due(&self, after: DateTime<Utc>, until: DateTime<Utc>) -> Result<()> {
        for t in self.tasks_coming_due(after, until)? {
            self.store().emit_task_due_webhook(t.id)?;
        }
        Ok(())
    }
}

// ---------- Sending ----------

async fn post(
    http: &reqwest::Client,
    url: &str,
    secret: &str,
    message_id: &str,
    event: &str,
    body: String,
) -> WebhookAttempt {
    let at = Utc::now();
    let r = http
        .post(url)
        .header(header::CONTENT_TYPE, "application/json")
        .header("webhook-id", message_id)
        .header("webhook-timestamp", at.timestamp())
        .header("webhook-signature", signature(secret, message_id, at.timestamp(), &body))
        .body(body)
        .send()
        .await;
    let (status, error) = match r {
        Ok(r) if r.status().is_success() => (Some(r.status().as_u16()), None),
        Ok(r) => {
            (Some(r.status().as_u16()), Some(trf!("the server responded {}", r.status().as_u16())))
        }
        Err(e) => (None, Some(describe(e))),
    };
    WebhookAttempt { at, event: event.into(), ok: error.is_none(), status, error }
}

impl Service {
    fn webhook_client(&self) -> Result<reqwest::Client> {
        reqwest::Client::builder()
            .timeout(TIMEOUT)
            // What is sent must reach the chosen address and no other.
            .redirect(redirect::Policy::none())
            .user_agent(concat!("Rustlook/", env!("CARGO_PKG_VERSION")))
            .danger_accept_invalid_certs(self.insecure_tls)
            .build()
            .map_err(|e| Error::Action(e.to_string()))
    }

    /// Sends the events as they happen, until the future is dropped. Each address goes on its
    /// own: a slow one does not hold up the others.
    pub async fn run_webhooks(self: Arc<Self>) {
        self.webhook_app("app.started");
        let mut sending = tokio::task::JoinSet::new();
        let mut busy = HashSet::new();
        let mut tasks_seen = Utc::now();
        loop {
            let now = Utc::now();
            log("tasks falling due", self.webhook_tasks_due(tasks_seen, now));
            tasks_seen = now;
            log("cleaning", self.store().purge_deliveries(now - Duration::days(KEEP_DAYS)));
            let due = self.store().webhooks_due(now).unwrap_or_default();
            for id in due {
                if busy.insert(id) {
                    let svc = self.clone();
                    sending.spawn(async move {
                        log("sending", svc.send_webhook_queue(id).await);
                        id
                    });
                }
            }
            let next = self.store().next_webhook_after(now).ok().flatten();
            let wait = next.and_then(|n| (n - now).to_std().ok()).unwrap_or(TICK).min(TICK);
            tokio::select! {
                _ = self.webhooks.wake.notified() => {}
                _ = tokio::time::sleep(wait) => {}
                Some(done) = sending.join_next() => {
                    if let Ok(id) = done {
                        busy.remove(&id);
                    }
                }
            }
        }
    }

    /// Sends what is due for a webhook, in order, until there is nothing left or it fails.
    async fn send_webhook_queue(&self, id: i64) -> Result<()> {
        let http = self.webhook_client()?;
        loop {
            let (w, secret, d) = {
                let store = self.store();
                let Some(d) = store.next_delivery(id, Utc::now())? else { return Ok(()) };
                (store.webhook(id)?.webhook, store.webhook_secret(id)?, d)
            };
            let attempt =
                post(&http, &w.url, &secret, &d.message_id, &d.event, d.payload.clone()).await;
            let store = self.store();
            store.set_webhook_attempt(id, &attempt)?;
            if attempt.ok {
                store.delete_delivery(d.id)?;
                continue;
            }
            tracing::warn!(webhook = id, event = %d.event, status = ?attempt.status,
                           "a webhook could not be delivered");
            // "Gone": the receiver asks not to be called again.
            if attempt.status == Some(410) {
                store.disable_webhook(id)?;
                return Ok(());
            }
            let now = Utc::now();
            match RETRIES.get(d.attempts as usize) {
                Some(&minutes) => store.delay_delivery(
                    id,
                    d.id,
                    now + Duration::minutes(minutes),
                    now + Duration::seconds(REST_SECONDS),
                )?,
                None => store.delete_delivery(d.id)?,
            }
            return Ok(());
        }
    }

    /// Reports that the program ends and gives it a moment to go out. What does not go out now
    /// is sent the next time.
    pub async fn stop_webhooks(&self) {
        self.webhook_app("app.stopped");
        let sent = async {
            while !self.store().webhooks_due(Utc::now()).is_ok_and(|due| due.is_empty()) {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        };
        let _ = tokio::time::timeout(QUIT, sent).await;
    }
}

#[cfg(test)]
#[path = "webhooks_tests.rs"]
mod tests;
