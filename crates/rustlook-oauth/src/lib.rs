// SPDX-License-Identifier: GPL-3.0-or-later
//! OAuth 2.0 para aplicaciones de escritorio (RFC 8252): código de autorización con
//! PKCE (RFC 7636) y retorno a un puerto local en 127.0.0.1.
//!
//! Flujo: [`Authorization::start`] abre un puerto, da la URL que hay que abrir en el
//! navegador, y [`Authorization::finish`] espera la vuelta y canjea el código por tokens.
//! [`refresh`] renueva el token de acceso con el de refresco.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use rustlook_core::OAuthProvider;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("falta el client ID de {0} (Preferencias → Cuentas en la nube)")]
    MissingClientId(&'static str),
    #[error("error de E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("error HTTP: {0}")]
    Http(#[from] reqwest::Error),
    #[error("el proveedor rechazó la petición: {0}")]
    Provider(String),
    #[error("respuesta de autorización no válida")]
    BadRedirect,
    #[error("el estado de la respuesta no coincide (posible ataque CSRF)")]
    StateMismatch,
    #[error("no se pudieron generar bytes aleatorios: {0}")]
    Random(String),
    #[error("se agotó el tiempo esperando la autorización en el navegador")]
    Timeout,
}

pub type Result<T> = std::result::Result<T, Error>;

/// Gmail API: leer y cambiar la respuesta automática (vacaciones).
pub const GOOGLE_SETTINGS_SCOPE: &str = "https://www.googleapis.com/auth/gmail.settings.basic";
/// Calendario por CalDAV.
pub const GOOGLE_CALENDAR_SCOPE: &str = "https://www.googleapis.com/auth/calendar";
/// Contactos por CardDAV.
pub const GOOGLE_CONTACTS_SCOPE: &str = "https://www.googleapis.com/auth/carddav";
const MS_IMAP_SCOPE: &str = "https://outlook.office.com/IMAP.AccessAsUser.All";
const MS_SMTP_SCOPE: &str = "https://outlook.office.com/SMTP.Send";
/// Microsoft Graph: ajustes del buzón (respuestas automáticas).
pub const MS_SETTINGS_SCOPE: &str = "https://graph.microsoft.com/MailboxSettings.ReadWrite";
/// Calendario por Graph.
pub const MS_CALENDARS_SCOPE: &str = "https://graph.microsoft.com/Calendars.ReadWrite";
/// Contactos por Graph.
pub const MS_CONTACTS_SCOPE: &str = "https://graph.microsoft.com/Contacts.ReadWrite";

/// Datos de la aplicación registrada en el proveedor y sus extremos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub client_id: String,
    /// Google lo exige también en apps de escritorio (no es secreto de verdad).
    pub client_secret: Option<String>,
    pub auth_url: String,
    pub token_url: String,
    pub scopes: Vec<String>,
    /// Parámetros extra para la URL de autorización.
    pub extra: Vec<(String, String)>,
    /// Host de la URL de retorno: `127.0.0.1` (Google) o `localhost` (Microsoft,
    /// que solo acepta registrar `http://localhost`). Siempre se escucha en local.
    pub redirect_host: String,
    /// Ámbitos que se piden al renovar el token de correo. Microsoft emite un token por
    /// recurso (Outlook o Graph), así que hay que decir cuál; Google no lo necesita.
    pub mail_scope: Option<String>,
}

impl Client {
    /// Cliente para un proveedor conocido, con los ámbitos de IMAP y SMTP.
    pub fn for_provider(
        provider: OAuthProvider,
        client_id: &str,
        client_secret: Option<&str>,
    ) -> Result<Self> {
        let client_id = client_id.trim();
        if client_id.is_empty() {
            return Err(Error::MissingClientId(provider.label()));
        }
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let (auth_url, token_url, scopes, extra, redirect_host) = match provider {
            OAuthProvider::Google => (
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://oauth2.googleapis.com/token",
                s(&[
                    "https://mail.google.com/",
                    GOOGLE_SETTINGS_SCOPE,
                    GOOGLE_CALENDAR_SCOPE,
                    GOOGLE_CONTACTS_SCOPE,
                ]),
                // Sin esto Google no devuelve token de refresco.
                vec![("access_type".into(), "offline".into()), ("prompt".into(), "consent".into())],
                "127.0.0.1",
            ),
            OAuthProvider::Microsoft => (
                "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                "https://login.microsoftonline.com/common/oauth2/v2.0/token",
                // El primer recurso (Outlook) es el del token que se recibe al autorizar;
                // los demás quedan consentidos para pedirlos luego con el refresco.
                s(&[
                    MS_IMAP_SCOPE,
                    MS_SMTP_SCOPE,
                    "offline_access",
                    MS_SETTINGS_SCOPE,
                    MS_CALENDARS_SCOPE,
                    MS_CONTACTS_SCOPE,
                ]),
                vec![],
                "localhost",
            ),
        };
        Ok(Self {
            client_id: client_id.into(),
            client_secret: client_secret.map(str::trim).filter(|s| !s.is_empty()).map(Into::into),
            auth_url: auth_url.into(),
            token_url: token_url.into(),
            scopes,
            extra,
            redirect_host: redirect_host.into(),
            mail_scope: (provider == OAuthProvider::Microsoft)
                .then(|| format!("{MS_IMAP_SCOPE} {MS_SMTP_SCOPE} offline_access")),
        })
    }
}

/// Tokens obtenidos. Se guardan como JSON en el llavero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: DateTime<Utc>,
}

impl Tokens {
    /// Caducado o a menos de un minuto de caducar.
    pub fn needs_refresh(&self, now: DateTime<Utc>) -> bool {
        self.expires_at - Duration::seconds(60) <= now
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    error: Option<String>,
    error_description: Option<String>,
}

fn random_token(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| Error::Random(e.to_string()))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

/// Reto PKCE S256 de un verificador.
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Autorización en curso: puerto local abierto esperando la vuelta del navegador.
pub struct Authorization {
    client: Client,
    listener: TcpListener,
    /// Mismo puerto en IPv6, por si el navegador resuelve `localhost` a ::1.
    listener6: Option<TcpListener>,
    redirect_uri: String,
    state: String,
    verifier: String,
    url: String,
}

impl Authorization {
    /// Abre el puerto de retorno y prepara la URL. `login_hint` sugiere la cuenta.
    pub async fn start(client: Client, login_hint: Option<&str>) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let listener6 = TcpListener::bind(("::1", port)).await.ok();
        let redirect_uri = format!("http://{}:{port}", client.redirect_host);
        let state = random_token(16)?;
        // 32 bytes → 43 caracteres, dentro de lo que exige RFC 7636 (43-128).
        let verifier = random_token(32)?;
        let mut url = Url::parse(&client.auth_url).map_err(|_| Error::BadRedirect)?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("response_type", "code")
                .append_pair("client_id", &client.client_id)
                .append_pair("redirect_uri", &redirect_uri)
                .append_pair("scope", &client.scopes.join(" "))
                .append_pair("state", &state)
                .append_pair("code_challenge", &pkce_challenge(&verifier))
                .append_pair("code_challenge_method", "S256");
            if let Some(h) = login_hint.filter(|h| !h.is_empty()) {
                q.append_pair("login_hint", h);
            }
            for (k, v) in &client.extra {
                q.append_pair(k, v);
            }
        }
        Ok(Self { client, listener, listener6, redirect_uri, state, verifier, url: url.into() })
    }

    /// URL que hay que abrir en el navegador.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Espera la vuelta del navegador (hasta `timeout`) y canjea el código.
    pub async fn finish(self, timeout: std::time::Duration) -> Result<Tokens> {
        let code = tokio::time::timeout(timeout, self.wait_for_code())
            .await
            .map_err(|_| Error::Timeout)??;
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("code_verifier", self.verifier.as_str()),
        ];
        form.push(("client_id", &self.client.client_id));
        if let Some(s) = &self.client.client_secret {
            form.push(("client_secret", s));
        }
        token_request(&self.client.token_url, &form, None).await
    }

    async fn wait_for_code(&self) -> Result<String> {
        loop {
            let (mut sock, _) = match &self.listener6 {
                Some(l6) => tokio::select! {
                    r = self.listener.accept() => r?,
                    r = l6.accept() => r?,
                },
                None => self.listener.accept().await?,
            };
            let mut buf = vec![0u8; 8192];
            let mut len = 0;
            // Basta con la línea de petición.
            while len < buf.len() {
                let n = sock.read(&mut buf[len..]).await?;
                if n == 0 {
                    break;
                }
                len += n;
                if buf[..len].windows(2).any(|w| w == b"\r\n") {
                    break;
                }
            }
            let req = String::from_utf8_lossy(&buf[..len]);
            let Some(target) = req.lines().next().and_then(|l| l.split(' ').nth(1)) else {
                continue;
            };
            let Ok(url) = Url::parse(&format!("http://localhost{target}")) else { continue };
            let param =
                |k: &str| url.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
            // Peticiones del navegador como /favicon.ico: se ignoran.
            if param("state").is_none() && param("code").is_none() && param("error").is_none() {
                reply(&mut sock, 404, "").await;
                continue;
            }
            let result = if param("state").as_deref() != Some(self.state.as_str()) {
                Err(Error::StateMismatch)
            } else if let Some(code) = param("code") {
                Ok(code)
            } else {
                let e = param("error").unwrap_or_default();
                let d = param("error_description").unwrap_or_default();
                Err(Error::Provider(format!("{e} {d}").trim().to_string()))
            };
            let body = match &result {
                Ok(_) => "Listo. Vuelve a Rustlook para terminar; puedes cerrar esta pestaña.",
                Err(_) => {
                    "No se pudo autorizar Rustlook. Vuelve a la aplicación para ver el error."
                }
            };
            reply(&mut sock, 200, body).await;
            return result;
        }
    }
}

async fn reply(sock: &mut tokio::net::TcpStream, status: u16, text: &str) {
    let html = format!(
        "<!DOCTYPE html><html lang=\"es\"><meta charset=\"utf-8\"><title>Rustlook</title>\
         <body style=\"font-family:sans-serif;text-align:center;margin-top:4em\"><p>{text}</p>"
    );
    let reason = if status == 200 { "OK" } else { "Not Found" };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    let _ = sock.write_all(resp.as_bytes()).await;
    let _ = sock.shutdown().await;
}

/// Renueva el token de acceso al correo. Si el proveedor no manda otro de refresco,
/// se conserva el anterior.
pub async fn refresh(client: &Client, refresh_token: &str) -> Result<Tokens> {
    refresh_scoped(client, refresh_token, client.mail_scope.as_deref()).await
}

/// Renueva pidiendo unos ámbitos concretos (p. ej. un token de Graph en Microsoft).
pub async fn refresh_scoped(
    client: &Client,
    refresh_token: &str,
    scope: Option<&str>,
) -> Result<Tokens> {
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client.client_id.as_str()),
    ];
    if let Some(s) = scope {
        form.push(("scope", s));
    }
    if let Some(s) = &client.client_secret {
        form.push(("client_secret", s));
    }
    token_request(&client.token_url, &form, Some(refresh_token)).await
}

async fn token_request(
    url: &str,
    form: &[(&str, &str)],
    previous_refresh: Option<&str>,
) -> Result<Tokens> {
    let resp = reqwest::Client::new().post(url).form(form).send().await?;
    let status = resp.status();
    let body: TokenResponse = resp.json().await?;
    if let Some(e) = body.error {
        let d = body.error_description.unwrap_or_default();
        return Err(Error::Provider(format!("{e}: {d}").trim_end_matches(": ").to_string()));
    }
    let Some(access_token) = body.access_token.filter(|_| status.is_success()) else {
        return Err(Error::Provider(format!("HTTP {status} sin token de acceso")));
    };
    Ok(Tokens {
        access_token,
        refresh_token: body.refresh_token.or(previous_refresh.map(Into::into)),
        expires_at: Utc::now() + Duration::seconds(body.expires_in.unwrap_or(3600)),
    })
}

#[cfg(test)]
mod tests;
