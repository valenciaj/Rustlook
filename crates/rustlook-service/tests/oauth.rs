// SPDX-License-Identifier: GPL-3.0-or-later
//! Cuenta OAuth de principio a fin: proveedor de tokens falso + Dovecot y SMTP de pruebas
//! con XOAUTH2 (token "token-valido"). Se salta sin `RUSTLOOK_TEST_IMAP` y `RUSTLOOK_TEST_SMTP`.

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

/// Proveedor falso: el refresco "r1" da "token-valido"; cualquier otro, invalid_grant.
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
        eprintln!("servidores de prueba no definidos: prueba omitida");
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
    };
    // Una cuenta con contraseña no entra por aquí.
    let pw = NewAccount { auth: AuthMethod::Password, ..new.clone() };
    assert!(svc.add_oauth_account(&pw, &expired("r1")).await.is_err());

    let acc = svc.add_oauth_account(&new, &expired("r1")).await.unwrap();
    // El token caducado se renueva solo, una vez, y se guarda.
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

    // Acceso revocado: hay que volver a autorizar.
    svc.save_tokens(&acc, &expired("revocado")).await.unwrap();
    let err = svc.sync_account(acc.id).await.unwrap_err();
    assert!(matches!(err, Error::ReauthRequired(id) if id == acc.id), "{err}");

    svc.remove_account(acc.id).await.unwrap();
    assert!(secrets.get(&SecretKind::OAuthTokens { account_id: acc.id }).await.unwrap().is_none());
}
