// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use axum::{Form, Json, Router, routing::post};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Servidor de tokens falso: comprueba PKCE y devuelve tokens fijos.
async fn fake_provider(challenge: Arc<Mutex<Option<String>>>) -> String {
    let app = Router::new().route(
        "/token",
        post(move |Form(f): Form<HashMap<String, String>>| {
            let challenge = challenge.clone();
            async move {
                let ok = |access: &str, refresh: Option<&str>| {
                    let mut v = serde_json::json!({"access_token": access, "expires_in": 3599, "token_type": "Bearer"});
                    if let Some(r) = refresh {
                        v["refresh_token"] = r.into();
                    }
                    Json(v)
                };
                match f["grant_type"].as_str() {
                    "authorization_code" => {
                        let expected = challenge.lock().unwrap().clone().unwrap();
                        if f["code"] != "codigo" || pkce_challenge(&f["code_verifier"]) != expected {
                            return Json(serde_json::json!({"error": "invalid_grant"}));
                        }
                        assert_eq!(f["client_id"], "cid");
                        assert_eq!(f["client_secret"], "csec");
                        ok("acceso-1", Some("refresco-1"))
                    }
                    "refresh_token" if f["refresh_token"] == "refresco-1" => ok("acceso-2", None),
                    _ => Json(serde_json::json!({"error": "invalid_grant", "error_description": "revocado"})),
                }
            }
        }),
    );
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

fn client(base: &str) -> Client {
    Client {
        client_id: "cid".into(),
        client_secret: Some("csec".into()),
        auth_url: format!("{base}/auth"),
        token_url: format!("{base}/token"),
        scopes: vec!["a".into(), "b".into()],
        extra: vec![("access_type".into(), "offline".into())],
        redirect_host: "127.0.0.1".into(),
        mail_scope: None,
    }
}

fn param(url: &str, k: &str) -> Option<String> {
    Url::parse(url).unwrap().query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned())
}

#[tokio::test]
async fn full_flow_and_refresh() {
    let challenge = Arc::new(Mutex::new(None));
    let base = fake_provider(challenge.clone()).await;
    let auth = Authorization::start(client(&base), Some("ana@example.com")).await.unwrap();
    let url = auth.url().to_string();
    assert_eq!(param(&url, "scope").unwrap(), "a b");
    assert_eq!(param(&url, "code_challenge_method").unwrap(), "S256");
    assert_eq!(param(&url, "login_hint").unwrap(), "ana@example.com");
    assert_eq!(param(&url, "access_type").unwrap(), "offline");
    *challenge.lock().unwrap() = param(&url, "code_challenge");

    // "Navegador": primero pide el favicon, luego vuelve con el código.
    let redirect = param(&url, "redirect_uri").unwrap();
    let state = param(&url, "state").unwrap();
    let browser = tokio::spawn(async move {
        let http = reqwest::Client::new();
        let r = http.get(format!("{redirect}/favicon.ico")).send().await.unwrap();
        assert_eq!(r.status(), 404);
        http.get(format!("{redirect}/?code=codigo&state={state}"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
    });
    let tokens = auth.finish(std::time::Duration::from_secs(10)).await.unwrap();
    assert!(browser.await.unwrap().contains("puedes cerrar"));
    assert_eq!(tokens.access_token, "acceso-1");
    assert_eq!(tokens.refresh_token.as_deref(), Some("refresco-1"));
    assert!(!tokens.needs_refresh(Utc::now()));
    assert!(tokens.needs_refresh(Utc::now() + Duration::seconds(3550)));

    let c = client(&base);
    let t2 = refresh(&c, "refresco-1").await.unwrap();
    assert_eq!(t2.access_token, "acceso-2");
    // Se conserva el token de refresco anterior.
    assert_eq!(t2.refresh_token.as_deref(), Some("refresco-1"));
    let err = refresh(&c, "otro").await.unwrap_err();
    assert!(matches!(err, Error::Provider(ref m) if m.contains("revocado")), "{err}");
}

#[tokio::test]
async fn wrong_state_is_rejected() {
    let auth = Authorization::start(client("http://127.0.0.1:1"), None).await.unwrap();
    let url = auth.url().to_string();
    assert!(param(&url, "login_hint").is_none());
    let redirect = param(&url, "redirect_uri").unwrap();
    tokio::spawn(async move {
        let _ = reqwest::get(format!("{redirect}/?code=x&state=malo")).await;
    });
    let err = auth.finish(std::time::Duration::from_secs(10)).await.unwrap_err();
    assert!(matches!(err, Error::StateMismatch));
}

#[tokio::test]
async fn provider_error_and_timeout() {
    let auth = Authorization::start(client("http://127.0.0.1:1"), None).await.unwrap();
    let url = auth.url().to_string();
    let (redirect, state) = (param(&url, "redirect_uri").unwrap(), param(&url, "state").unwrap());
    tokio::spawn(async move {
        let _ = reqwest::get(format!("{redirect}/?error=access_denied&state={state}")).await;
    });
    let err = auth.finish(std::time::Duration::from_secs(10)).await.unwrap_err();
    assert!(matches!(err, Error::Provider(ref m) if m == "access_denied"), "{err}");

    let auth = Authorization::start(client("http://127.0.0.1:1"), None).await.unwrap();
    let err = auth.finish(std::time::Duration::from_millis(50)).await.unwrap_err();
    assert!(matches!(err, Error::Timeout));
}

#[test]
fn providers() {
    let g = Client::for_provider(OAuthProvider::Google, " id ", Some("")).unwrap();
    assert_eq!(g.client_id, "id");
    assert_eq!(g.client_secret, None);
    assert_eq!(
        g.scopes,
        [
            "https://mail.google.com/",
            GOOGLE_SETTINGS_SCOPE,
            crate::GOOGLE_CALENDAR_SCOPE,
            crate::GOOGLE_CONTACTS_SCOPE
        ]
    );
    assert_eq!(g.mail_scope, None);
    let m = Client::for_provider(OAuthProvider::Microsoft, "id", None).unwrap();
    assert!(m.scopes.iter().any(|s| s == "offline_access"));
    assert!(m.scopes[0].starts_with("https://outlook.office.com/"));
    assert!(!m.mail_scope.as_deref().unwrap().contains("graph"));
    assert_eq!((g.redirect_host.as_str(), m.redirect_host.as_str()), ("127.0.0.1", "localhost"));
    assert!(matches!(
        Client::for_provider(OAuthProvider::Google, "  ", None),
        Err(Error::MissingClientId("Google"))
    ));
}

#[test]
fn pkce_is_base64url_sha256() {
    // SHA-256("abc") = ba7816bf…, en base64url sin relleno.
    assert_eq!(pkce_challenge("abc"), "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0");
}

#[tokio::test]
async fn localhost_redirect_works() {
    let c = Client { redirect_host: "localhost".into(), ..client("http://127.0.0.1:1") };
    let auth = Authorization::start(c, None).await.unwrap();
    let url = auth.url().to_string();
    let redirect = param(&url, "redirect_uri").unwrap();
    assert!(redirect.starts_with("http://localhost:"), "{redirect}");
    let state = param(&url, "state").unwrap();
    tokio::spawn(async move {
        let _ = reqwest::get(format!("{redirect}/?error=access_denied&state={state}")).await;
    });
    let err = auth.finish(std::time::Duration::from_secs(10)).await.unwrap_err();
    assert!(matches!(err, Error::Provider(_)), "{err}");
}
