// SPDX-License-Identifier: GPL-3.0-or-later
//! The JMAP session and its requests: calls, uploads and downloads.

use super::{Events, text};
use crate::{Credential, Error, Result};
use reqwest::{RequestBuilder, Response, StatusCode, header};
use rustlook_core::{JmapLogin, JmapServer};
use rustlook_i18n::{tr, trf};
use serde_json::{Value, json};
use std::time::Duration;
use url::{Url, form_urlencoded::byte_serialize};

pub(super) const CORE: &str = "urn:ietf:params:jmap:core";
pub(super) const MAIL: &str = "urn:ietf:params:jmap:mail";
pub(super) const SUBMISSION: &str = "urn:ietf:params:jmap:submission";

const CONNECT: Duration = Duration::from_secs(20);
const CALL: Duration = Duration::from_secs(60);
/// For a whole message, which may have large attachments.
const TRANSFER: Duration = Duration::from_secs(10 * 60);
const MAX_REDIRECTS: usize = 5;

#[derive(Clone)]
enum Auth {
    Basic { user: String, password: String },
    Bearer(String),
}

pub(super) struct Http {
    http: reqwest::Client,
    auth: Auth,
    pub(super) account: String,
    /// Account that sends, if the server lets this user send.
    pub(super) submission: Option<String>,
    api: Url,
    upload: String,
    download: String,
    events: String,
    base: Url,
    pub(super) max_get: usize,
    pub(super) max_set: usize,
    max_upload: Option<usize>,
    /// Stands for UIDVALIDITY: another server or account gives another number.
    pub(super) validity: u32,
}

impl Http {
    pub(super) async fn connect(
        server: &JmapServer,
        credential: &Credential,
        insecure_tls: bool,
    ) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT)
            .redirect(reqwest::redirect::Policy::none())
            .tls_danger_accept_invalid_certs(insecure_tls)
            .build()?;
        let auth = match (credential, server.login) {
            (Credential::OAuth2(token), _) | (Credential::Password(token), JmapLogin::Token) => {
                Auth::Bearer(token.clone())
            }
            (Credential::Password(password), JmapLogin::Password) => {
                Auth::Basic { user: server.username.clone(), password: password.clone() }
            }
        };
        let start = safe_url(&server.session_url())?;
        let (base, session) = read_session(&http, &auth, start).await?;

        let account = primary(&session, MAIL)
            .ok_or_else(|| Error::Protocol(tr("this JMAP server has no mail").into()))?;
        let limits = &session["capabilities"][CORE];
        let limit = |name: &str| limits[name].as_u64().and_then(|n| usize::try_from(n).ok());
        let at_least_one = |name: &str| limit(name).unwrap_or(500).max(1);
        let api = safe_url(join(&base, &text(&session, "apiUrl")?)?.as_str())?;
        Ok(Self {
            validity: validity(api.host_str().unwrap_or_default(), &account),
            submission: primary(&session, SUBMISSION),
            upload: text(&session, "uploadUrl")?,
            download: text(&session, "downloadUrl")?,
            events: session["eventSourceUrl"].as_str().unwrap_or_default().to_string(),
            max_get: at_least_one("maxObjectsInGet"),
            max_set: at_least_one("maxObjectsInSet"),
            max_upload: limit("maxSizeUpload").filter(|n| *n > 0),
            http,
            auth,
            account,
            api,
            base,
        })
    }

    /// Makes the calls in one request. Fails if any of them does.
    pub(super) async fn call<const N: usize>(
        &self,
        calls: [(&str, Value); N],
    ) -> Result<[Value; N]> {
        let ids: Vec<String> = (0..N).map(|i| i.to_string()).collect();
        let answers = self.call_all(calls).await?;
        let mut out = std::array::from_fn(|_| Value::Null);
        for (slot, id) in out.iter_mut().zip(&ids) {
            let answer = answers.iter().find(|a| a[2] == **id);
            let answer = answer.ok_or_else(|| Error::Protocol("JMAP: methodResponses".into()))?;
            *slot = answer[1].clone();
        }
        Ok(out)
    }

    /// Like [`call`](Self::call), with every answer as it comes: `[name, arguments, call]`.
    pub(super) async fn call_all<const N: usize>(
        &self,
        calls: [(&str, Value); N],
    ) -> Result<Vec<Value>> {
        let sends = calls
            .iter()
            .any(|(m, _)| m.starts_with("Identity/") || m.starts_with("EmailSubmission/"));
        let using: &[&str] = if sends { &[CORE, MAIL, SUBMISSION] } else { &[CORE, MAIL] };
        let calls: Vec<Value> = calls
            .into_iter()
            .enumerate()
            .map(|(i, (method, args))| json!([method, args, i.to_string()]))
            .collect();
        let body = json!({ "using": using, "methodCalls": calls });
        let request = self.http.post(self.api.clone()).json(&body).timeout(CALL);
        let mut answer: Value = self.send(request).await?.json().await?;
        let answers = match answer["methodResponses"].take() {
            Value::Array(a) => a,
            _ => return Err(Error::Protocol("JMAP: methodResponses".into())),
        };
        match answers.iter().find(|a| a[0] == "error") {
            Some(e) => Err(super::refusal(&e[1])),
            None => Ok(answers),
        }
    }

    /// Content of a message. `None` if it is no longer there.
    pub(super) async fn download(&self, blob: &str) -> Result<Option<Vec<u8>>> {
        let url = self.expand(
            &self.download,
            &[
                ("accountId", &self.account),
                ("blobId", blob),
                ("name", "message.eml"),
                ("type", "application/octet-stream"),
            ],
        )?;
        match self.send(self.http.get(url).timeout(TRANSFER)).await {
            Ok(r) => Ok(Some(r.bytes().await?.to_vec())),
            Err(Error::HttpStatus(404)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Uploads a message and returns its `blobId`.
    pub(super) async fn upload(&self, raw: &[u8]) -> Result<String> {
        if self.max_upload.is_some_and(|max| raw.len() > max) {
            return Err(Error::Jmap {
                kind: "tooLarge".into(),
                detail: tr("the message is larger than the server accepts").into(),
            });
        }
        let url = self.expand(&self.upload, &[("accountId", &self.account)])?;
        let request = self
            .http
            .post(url)
            .header(header::CONTENT_TYPE, "message/rfc822")
            .body(raw.to_vec())
            .timeout(TRANSFER);
        let answer: Value = self.send(request).await?.json().await?;
        text(&answer, "blobId")
    }

    pub(super) async fn events(&self) -> Result<Events> {
        let ping = super::events::PING.as_secs().to_string();
        let url = self.expand(
            &self.events,
            &[("types", "Email,Mailbox"), ("closeafter", "no"), ("ping", &ping)],
        )?;
        let request = self.http.get(url).header(header::ACCEPT, "text/event-stream");
        // The connection stays open; only the answer has a limit.
        let r = tokio::time::timeout(CALL, self.send(request))
            .await
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??;
        Ok(Events::new(r))
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response> {
        check(authorized(request, &self.auth).send().await?)
    }

    /// Fills in a URL template of the session (RFC 6570, level 1).
    fn expand(&self, template: &str, values: &[(&str, &str)]) -> Result<Url> {
        let mut url = template.to_string();
        for (name, value) in values {
            let value: String = byte_serialize(value.as_bytes()).collect();
            url = url.replace(&format!("{{{name}}}"), &value.replace('+', "%20"));
        }
        safe_url(join(&self.base, &url)?.as_str())
    }
}

fn authorized(request: RequestBuilder, auth: &Auth) -> RequestBuilder {
    match auth {
        Auth::Basic { user, password } => request.basic_auth(user, Some(password)),
        Auth::Bearer(token) => request.bearer_auth(token),
    }
}

fn check(r: Response) -> Result<Response> {
    match r.status() {
        s if s.is_success() => Ok(r),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::Auth),
        s => Err(Error::HttpStatus(s.as_u16())),
    }
}

/// Reads the session, following redirects (`/.well-known/jmap` usually is one). The password only
/// goes to the server that was written or to one of the same domain.
async fn read_session(http: &reqwest::Client, auth: &Auth, start: Url) -> Result<(Url, Value)> {
    let mut url = start.clone();
    for _ in 0..=MAX_REDIRECTS {
        let request = http.get(url.clone()).header(header::ACCEPT, "application/json");
        let r = authorized(request, auth).timeout(CALL).send().await?;
        if !r.status().is_redirection() {
            let session: Value = check(r)?.json().await.map_err(|_| {
                Error::Protocol(tr("there is no JMAP server at that address").into())
            })?;
            return Ok((url, session));
        }
        let to = r.headers().get(header::LOCATION).and_then(|l| l.to_str().ok());
        let to = safe_url(join(&url, to.unwrap_or_default())?.as_str())?;
        if !same_site(&start, &to) {
            return Err(Error::Protocol(trf!(
                "the server sends you to {0}; if you trust it, enter that address",
                to.as_str()
            )));
        }
        url = to;
    }
    Err(Error::Protocol(tr("there is no JMAP server at that address").into()))
}

/// Is it the same host, or is one inside the other's domain?
fn same_site(a: &Url, b: &Url) -> bool {
    let (Some(url::Host::Domain(x)), Some(url::Host::Domain(y))) = (a.host(), b.host()) else {
        return a.host() == b.host();
    };
    x == y || x.ends_with(&format!(".{y}")) || y.ends_with(&format!(".{x}"))
}

fn join(base: &Url, url: &str) -> Result<Url> {
    base.join(url).map_err(|_| Error::Protocol(trf!("invalid URL: {0}", url)))
}

/// Only HTTPS, except on this computer.
fn safe_url(url: &str) -> Result<Url> {
    let parsed = Url::parse(url).map_err(|_| Error::Protocol(trf!("invalid URL: {0}", url)))?;
    let local = match parsed.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if parsed.scheme() == "https" || (parsed.scheme() == "http" && local) {
        return Ok(parsed);
    }
    Err(Error::Protocol(trf!("the address is not secure (https): {0}", url)))
}

/// Account to use for a capability: the main one or, failing that, the first that has it.
fn primary(session: &Value, capability: &str) -> Option<String> {
    if let Some(id) = session["primaryAccounts"][capability].as_str() {
        return Some(id.to_string());
    }
    session["accounts"]
        .as_object()?
        .iter()
        .find(|(_, a)| a["accountCapabilities"].get(capability).is_some())
        .map(|(id, _)| id.clone())
}

/// FNV-1a: it must not change between versions, or everything would be downloaded again.
fn validity(host: &str, account: &str) -> u32 {
    let bytes = host.bytes().chain([0]).chain(account.bytes());
    bytes.fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193)).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_safe_addresses() {
        for ok in ["https://example.com/jmap", "http://localhost:8080/", "http://127.0.0.1:1/"] {
            assert!(safe_url(ok).is_ok(), "{ok}");
        }
        for bad in ["http://example.com/", "ftp://example.com", "http://localhost.evil.com/", ""] {
            assert!(safe_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn redirects_within_the_domain() {
        let u = |s: &str| Url::parse(s).unwrap();
        let start = u("https://example.com/.well-known/jmap");
        assert!(same_site(&start, &u("https://mail.example.com/session")));
        assert!(same_site(&u("https://www.example.com"), &u("https://example.com")));
        assert!(!same_site(&start, &u("https://badexample.com/")));
        assert!(!same_site(&u("https://127.0.0.1"), &u("https://127.0.0.2")));
    }

    #[test]
    fn main_account() {
        let session = json!({
            "primaryAccounts": { MAIL: "a" },
            "accounts": { "b": { "accountCapabilities": { SUBMISSION: {} } } },
        });
        assert_eq!(primary(&session, MAIL).as_deref(), Some("a"));
        assert_eq!(primary(&session, SUBMISSION).as_deref(), Some("b"));
        assert_eq!(primary(&session, CORE), None);
        assert_ne!(validity("x", "a"), validity("y", "a"));
    }
}
