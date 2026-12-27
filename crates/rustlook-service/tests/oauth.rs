// SPDX-License-Identifier: GPL-3.0-or-later
//! OAuth account end to end: fake token provider + test Dovecot and SMTP with XOAUTH2 (token
//! "token-valido"). Skipped without `RUSTLOOK_TEST_IMAP` and `RUSTLOOK_TEST_SMTP`.

use axum::{Form, Json, Router, routing::post};
use chrono::{Duration, Utc};
use rustlook_core::{
    AuthMethod, NewAccount, OAuthProvider, OutgoingMessage, Security, ServerConfig,
};
use rustlook_oauth::{Client, Tokens};
use rustlook_secrets::{MemorySecrets, SecretKind, SecretStore};
use rustlook_service::{Error, Service};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const USER: &str = "ana@example.com";

fn server(var: &str, security: Security) -> Option<ServerConfig> {
    let addr = std::env::var(var).ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    Some(ServerConfig {
        host: host.into(),
        port: port.parse().ok()?,
        security,
        username: USER.into(),
    })
}

/// Fake provider: refresh "r1" gives "token-valido"; any other, invalid_grant.
async fn fake_provider(calls: Arc<AtomicUsize>) -> Client {
    let app = Router::new().route(
        "/token",
        post(move |Form(f): Form<HashMap<String, String>>| {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                if f.get("refresh_token").map(String::as_str) == Some("r1") {
                    Json(serde_json::json!({"access_token": "token-valido", "expires_in": 3600}))
                } else {
                    Json(serde_json::json!({"error": "invalid_grant", "error_description": "revocado"}))
                }
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    Client {
        client_id: "cid".into(),
        client_secret: None,
        auth_url: format!("http://{addr}/auth"),
        token_url: format!("http://{addr}/token"),
        scopes: vec!["https://mail.google.com/".into()],
        extra: vec![],
        redirect_host: "127.0.0.1".into(),
        mail_scope: None,
    }
}

fn expired(refresh: &str) -> Tokens {
    Tokens {
        access_token: "caducado".into(),
        refresh_token: Some(refresh.into()),
        expires_at: Utc::now() - Duration::minutes(5),
    }
}

#[tokio::test]
async fn oauth_account_refreshes_syncs_and_sends() {
    let (Some(imap), Some(smtp)) = (
        server("RUSTLOOK_TEST_IMAP", Security::Tls),
        server("RUSTLOOK_TEST_SMTP", Security::Starttls),
    ) else {
        eprintln!("test servers not set: test skipped");
        return;
    };
    let secrets = Arc::new(MemorySecrets::default());
    let svc = Service::in_memory(secrets.clone()).unwrap().with_insecure_tls_for_tests();
    let calls = Arc::new(AtomicUsize::new(0));
    assert!(!svc.oauth_available(OAuthProvider::Google));
    svc.set_oauth_client(OAuthProvider::Google, fake_provider(calls.clone()).await);
    assert!(svc.oauth_available(OAuthProvider::Google));

    let new = NewAccount {
        display_name: "Ana".into(),
        email: USER.into(),
        imap,
        smtp,
        auth: AuthMethod::OAuth { provider: OAuthProvider::Google },
        jmap: None,
    };
    // A password account does not get in this way.
    let pw = NewAccount { auth: AuthMethod::Password, ..new.clone() };
    assert!(svc.add_oauth_account(&pw, &expired("r1")).await.is_err());

    let acc = svc.add_oauth_account(&new, &expired("r1")).await.unwrap();
    // The expired token renews itself, once, and is stored.
    svc.sync_account(acc.id).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let saved =
        secrets.get(&SecretKind::OAuthTokens { account_id: acc.id }).await.unwrap().unwrap();
    let saved: Tokens = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved.access_token, "token-valido");
    assert_eq!(saved.refresh_token.as_deref(), Some("r1"));

    let out = OutgoingMessage {
        to: vec![rustlook_core::Address { name: None, email: "pepe@example.org".into() }],
        subject: "Enviado con OAuth".into(),
        body_text: "Hola".into(),
        ..Default::default()
    };
    svc.send_message(acc.id, &out).await.unwrap();

    // Access revoked: it must be authorised again.
    svc.save_tokens(&acc, &expired("revocado")).await.unwrap();
    let err = svc.sync_account(acc.id).await.unwrap_err();
    assert!(matches!(err, Error::ReauthRequired(id) if id == acc.id), "{err}");

    svc.remove_account(acc.id).await.unwrap();
    assert!(secrets.get(&SecretKind::OAuthTokens { account_id: acc.id }).await.unwrap().is_none());
}

/// Fake Gmail and Graph: they store what they receive; the token "sin-permiso" gives 403.
async fn fake_apis(log: Arc<std::sync::Mutex<Vec<(String, String, serde_json::Value)>>>) -> String {
    use axum::http::{HeaderMap, StatusCode};
    let handler = move |method: &'static str| {
        let log = log.clone();
        move |headers: HeaderMap, Json(body): Json<serde_json::Value>| {
            let log = log.clone();
            async move {
                let auth = headers["authorization"].to_str().unwrap().to_string();
                if auth.ends_with("sin-permiso") {
                    return StatusCode::FORBIDDEN;
                }
                log.lock().unwrap().push((method.to_string(), auth, body));
                StatusCode::OK
            }
        }
    };
    let app = Router::new()
        .route("/gmail/v1/users/me/settings/vacation", axum::routing::put(handler("gmail")))
        .route("/v1.0/me/mailboxSettings", axum::routing::patch(handler("graph")));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

/// Fake Microsoft provider: with a Graph scope it gives a Graph token and another refresh token.
async fn fake_ms_tokens(scopes: Arc<std::sync::Mutex<Vec<String>>>) -> Client {
    let app = Router::new().route(
        "/token",
        post(move |Form(f): Form<HashMap<String, String>>| {
            let scopes = scopes.clone();
            async move {
                let scope = f.get("scope").cloned().unwrap_or_default();
                scopes.lock().unwrap().push(scope.clone());
                if f["refresh_token"] == "revocado" {
                    return Json(serde_json::json!({"error": "invalid_grant"}));
                }
                if scope.contains("graph.microsoft.com") {
                    Json(serde_json::json!({"access_token": "graph-1", "refresh_token": "r2", "expires_in": 3600}))
                } else {
                    Json(serde_json::json!({"access_token": "token-valido", "expires_in": 3600}))
                }
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    Client {
        token_url: format!("http://{addr}/token"),
        ..Client::for_provider(OAuthProvider::Microsoft, "cid", None).unwrap()
    }
}

fn cloud_account(provider: OAuthProvider) -> NewAccount {
    let s = |host: &str| ServerConfig {
        host: host.into(),
        port: 993,
        security: Security::Tls,
        username: USER.into(),
    };
    NewAccount {
        display_name: "Ana".into(),
        email: USER.into(),
        imap: s("imap.example.com"),
        smtp: s("smtp.example.com"),
        auth: AuthMethod::OAuth { provider },
        jmap: None,
    }
}

fn valid(access: &str, refresh: &str) -> Tokens {
    Tokens {
        access_token: access.into(),
        refresh_token: Some(refresh.into()),
        expires_at: Utc::now() + Duration::hours(1),
    }
}

#[tokio::test]
async fn autoreply_goes_to_gmail_and_graph() {
    use rustlook_core::AutoReply;
    use rustlook_service::cloud::CloudEndpoints;
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let scopes = Arc::new(std::sync::Mutex::new(Vec::new()));
    let base = fake_apis(log.clone()).await;
    let secrets = Arc::new(MemorySecrets::default());
    let svc = Service::in_memory(secrets.clone()).unwrap();
    svc.set_cloud_endpoints(CloudEndpoints {
        gmail: base.clone(),
        graph: base,
        ..Default::default()
    });
    svc.set_oauth_client(OAuthProvider::Microsoft, fake_ms_tokens(scopes.clone()).await);

    let ar = AutoReply {
        enabled: true,
        subject: "Fuera".into(),
        body: "Vuelvo el lunes".into(),
        until: None,
    };

    // Google: the same mail token works for the Gmail API.
    let g = svc
        .add_oauth_account(&cloud_account(OAuthProvider::Google), &valid("tok-g", "rg"))
        .await
        .unwrap();
    svc.set_autoreply(g.id, &ar).await.unwrap();
    // Without changes it is not sent again.
    svc.set_autoreply(g.id, &ar).await.unwrap();
    {
        let l = log.lock().unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].0.as_str(), l[0].1.as_str()), ("gmail", "Bearer tok-g"));
        assert_eq!(l[0].2["enableAutoReply"], true);
    }
    assert_eq!(svc.store().autoreply(g.id).unwrap(), ar);

    // Microsoft: separate token for Graph; the new refresh token is stored, not the Graph one.
    let ms = cloud_account(OAuthProvider::Microsoft);
    let ms = NewAccount { email: "ana@empresa.es".into(), ..ms };
    let m = svc.add_oauth_account(&ms, &valid("tok-m", "r1")).await.unwrap();
    svc.set_autoreply(m.id, &ar).await.unwrap();
    {
        let l = log.lock().unwrap();
        assert_eq!((l[1].0.as_str(), l[1].1.as_str()), ("graph", "Bearer graph-1"));
        assert_eq!(l[1].2["automaticRepliesSetting"]["status"], "alwaysEnabled");
    }
    assert!(scopes.lock().unwrap()[0].contains("MailboxSettings.ReadWrite"));
    let saved = secrets.get(&SecretKind::OAuthTokens { account_id: m.id }).await.unwrap().unwrap();
    let saved: Tokens = serde_json::from_str(&saved).unwrap();
    assert_eq!(
        (saved.access_token.as_str(), saved.refresh_token.as_deref()),
        ("tok-m", Some("r2"))
    );

    // Account authorised without the new permission: 403 → authorise again, and it is not saved.
    svc.save_tokens(&g, &valid("sin-permiso", "rg")).await.unwrap();
    let off = AutoReply { enabled: false, ..ar.clone() };
    let err = svc.set_autoreply(g.id, &off).await.unwrap_err();
    assert!(matches!(err, Error::ReauthRequired(id) if id == g.id), "{err}");
    assert_eq!(svc.store().autoreply(g.id).unwrap(), ar);
    // Refresh token revoked at Microsoft: same thing.
    svc.save_tokens(&m, &valid("tok-m", "revocado")).await.unwrap();
    assert!(matches!(svc.set_autoreply(m.id, &off).await, Err(Error::ReauthRequired(_))));
}
