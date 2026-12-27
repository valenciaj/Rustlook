// SPDX-License-Identifier: GPL-3.0-or-later
//! Unsubscribing from newsletters with the `List-Unsubscribe` header (RFC 2369) and its
//! one-click variant (RFC 8058).

use crate::aliases::own;
use crate::{Error, Result, Service};
use reqwest::{Url, header, redirect};
use rustlook_core::{Address, OutgoingMessage};
use rustlook_i18n::{tr, trf};
use rustlook_mail::parse;
use std::net::{IpAddr, Ipv6Addr};

/// Body of the one-click request, fixed by RFC 8058. It is also the value that the
/// `List-Unsubscribe-Post` header must have.
const ONE_CLICK: &str = "List-Unsubscribe=One-Click";

/// Way of leaving a newsletter. When a message offers several, the one with fewest steps.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Unsubscribe {
    /// A request to this address is enough.
    OneClick { url: String },
    /// By sending this message.
    Email { to: String, subject: String, body: String },
    /// Only by hand, on this page.
    Web { url: String },
}

impl Unsubscribe {
    /// Who receives the request: the web server or the email address.
    pub fn target(&self) -> String {
        match self {
            Self::Email { to, .. } => to.clone(),
            Self::OneClick { url } | Self::Web { url } => Url::parse(url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_else(|| url.clone()),
        }
    }
}

/// Reads the headers `List-Unsubscribe` and `List-Unsubscribe-Post`.
fn choose(list: &str, post: Option<&str>) -> Option<Unsubscribe> {
    let addresses = addresses(list);
    let web = |schemes: &[&str]| {
        addresses.iter().find(|u| schemes.contains(&u.scheme()) && u.has_host()).map(Url::to_string)
    };
    if post.is_some_and(|p| p.trim().eq_ignore_ascii_case(ONE_CLICK))
        && let Some(url) = web(&["https"])
    {
        return Some(Unsubscribe::OneClick { url });
    }
    addresses
        .iter()
        .find_map(mailto)
        .or_else(|| web(&["https", "http"]).map(|url| Unsubscribe::Web { url }))
}

/// The addresses go between `<>`; some senders forget them.
fn addresses(list: &str) -> Vec<Url> {
    let parts: Vec<&str> = if list.contains('<') {
        list.split('<').skip(1).filter_map(|p| p.split_once('>')).map(|(a, _)| a).collect()
    } else {
        list.split(',').collect()
    };
    parts
        .into_iter()
        // A long address may be folded over several lines.
        .map(|a| a.split_whitespace().collect::<String>())
        .filter_map(|a| Url::parse(&a).ok())
        .collect()
}

/// Only recipient, subject and body are used: the sender must not be able to add anything else.
fn mailto(url: &Url) -> Option<Unsubscribe> {
    if url.scheme() != "mailto" {
        return None;
    }
    // The recipient as one more parameter, to decode everything alike. In `mailto:` a "+" is a
    // plus sign and not a space.
    let query = url.query().unwrap_or_default();
    let all = format!("mailto:?to={}&{query}", url.path()).replace('+', "%2B");
    let all = Url::parse(&all).ok()?;
    let get = |name: &str| {
        all.query_pairs()
            .find(|(k, v)| k.eq_ignore_ascii_case(name) && !v.trim().is_empty())
            .map(|(_, v)| v.trim().to_string())
    };
    let to = get("to")?.split(',').next()?.trim().to_string();
    if !to.contains('@') {
        return None;
    }
    let subject = get("subject").unwrap_or_else(|| "unsubscribe".into());
    let subject = subject.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(Unsubscribe::Email { to, subject, body: get("body").unwrap_or_default() })
}

/// Is it an address of this computer or the local network? A message must not be able to send
/// requests there.
pub(crate) fn is_local(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default().trim_end_matches('.').to_ascii_lowercase();
    let ip = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>();
    match ip.map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V4(ip)) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
        }
        Ok(IpAddr::V6(ip)) => {
            ip == Ipv6Addr::LOCALHOST
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
        }
        Err(_) => host == "localhost" || [".localhost", ".local"].iter().any(|s| host.ends_with(s)),
    }
}

impl Service {
    /// How to unsubscribe from the newsletter the message belongs to, or `None` if it does not
    /// say.
    pub fn unsubscribe_method(&self, message_id: i64) -> Result<Option<Unsubscribe>> {
        let raw = {
            let store = self.store();
            store.message(message_id)?;
            store.message_raw(message_id)?
        };
        let Some(raw) = raw else { return Ok(None) };
        Ok(parse::header(&raw, "List-Unsubscribe").and_then(|list| {
            choose(&list, parse::header(&raw, "List-Unsubscribe-Post").as_deref())
        }))
    }

    /// Unsubscribes from the newsletter of the message. Fails if it can only be done by hand on
    /// a web page.
    pub async fn unsubscribe(&self, message_id: i64) -> Result<Unsubscribe> {
        let method = self.unsubscribe_method(message_id)?.ok_or_else(|| {
            Error::Action(tr("the message does not say how to unsubscribe").into())
        })?;
        match &method {
            Unsubscribe::OneClick { url } => self.unsubscribe_one_click(url).await?,
            Unsubscribe::Email { to, subject, body } => {
                let (account_id, m) = {
                    let store = self.store();
                    let m = store.message(message_id)?;
                    (store.folder(m.folder_id)?.account_id, m)
                };
                // From the alias that is subscribed, if it is one.
                let addresses = self.sender_addresses(account_id)?;
                let from = m.to.iter().chain(&m.cc).find_map(|a| own(&addresses, &a.email));
                let out = OutgoingMessage {
                    to: vec![Address { name: None, email: to.clone() }],
                    subject: subject.clone(),
                    body_text: body.clone(),
                    from: from.map(|a| a.email.clone()),
                    ..Default::default()
                };
                self.send_message(account_id, &out).await?;
            }
            Unsubscribe::Web { url } => {
                return Err(Error::Action(trf!(
                    "this newsletter can only be cancelled on its web page: {url}",
                    url = url
                )));
            }
        }
        Ok(method)
    }

    async fn unsubscribe_one_click(&self, url: &str) -> Result<()> {
        let action = |e: &dyn std::fmt::Display| Error::Action(e.to_string());
        let url = Url::parse(url).map_err(|e| action(&e))?;
        if is_local(&url) && !self.insecure_tls {
            return Err(action(&tr("the unsubscribe address points to the local network")));
        }
        // RFC 8058: no cookies or other context, and the answer must not be a redirect.
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .redirect(redirect::Policy::none())
            .danger_accept_invalid_certs(self.insecure_tls)
            .build()
            .map_err(|e| action(&e))?;
        let resp = http
            .post(url)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(ONE_CLICK)
            .send()
            .await
            // Without the address: it identifies the subscriber.
            .map_err(|e| action(&e.without_url()))?;
        if !resp.status().is_success() {
            return Err(action(&trf!("the server responded {}", resp.status())));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POST: Option<&str> = Some("List-Unsubscribe=One-Click");

    fn email(to: &str, subject: &str, body: &str) -> Option<Unsubscribe> {
        Some(Unsubscribe::Email { to: to.into(), subject: subject.into(), body: body.into() })
    }

    #[test]
    fn prefers_the_way_with_fewest_steps() {
        let both = "<mailto:baja@example.com>, <https://example.com/baja?u=1>";
        assert_eq!(
            choose(both, POST),
            Some(Unsubscribe::OneClick { url: "https://example.com/baja?u=1".into() })
        );
        assert_eq!(choose(both, None), email("baja@example.com", "unsubscribe", ""));
        let web = Some(Unsubscribe::Web { url: "https://example.com/baja".into() });
        assert_eq!(choose("<https://example.com/baja>", None), web);
        assert_eq!(choose("https://example.com/baja", None), web, "without <>");
    }

    #[test]
    fn one_click_needs_https() {
        assert_eq!(
            choose("<http://example.com/baja>", POST),
            Some(Unsubscribe::Web { url: "http://example.com/baja".into() })
        );
    }

    #[test]
    fn reads_mailto_parameters() {
        assert_eq!(
            choose(
                "<mailto:baja+ab%2Bc@example.com?subject=Baja%20ya&body=a+b&bcc=x@example.org>",
                None
            ),
            email("baja+ab+c@example.com", "Baja ya", "a+b")
        );
        assert_eq!(
            choose("<mailto:a@example.com,b@example.com?subject=x%0D%0ABcc:%20c@d.es>", None),
            email("a@example.com", "x Bcc: c@d.es", ""),
            "one recipient and no line breaks"
        );
    }

    #[test]
    fn joins_folded_addresses_and_ignores_the_rest() {
        assert_eq!(
            choose("\r\n <https://example.com/ba\r\n\tja>", POST),
            Some(Unsubscribe::OneClick { url: "https://example.com/baja".into() })
        );
        for bad in ["", "<>", "NO", "<javascript:alert(1)>", "<file:///etc/passwd>", "<mailto:>"] {
            assert_eq!(choose(bad, POST), None, "{bad}");
        }
    }

    #[test]
    fn detects_local_addresses() {
        for local in [
            "https://localhost/x",
            "https://127.0.0.1/x",
            "https://192.168.1.1/x",
            "https://[::1]/x",
            "https://[::ffff:10.0.0.1]/x",
            "https://router.local/x",
        ] {
            assert!(is_local(&Url::parse(local).unwrap()), "{local}");
        }
        for public in ["https://example.com/x", "https://93.184.216.34/x", "https://local.es/x"] {
            assert!(!is_local(&Url::parse(public).unwrap()), "{public}");
        }
    }

    /// Web server that keeps the requests received and answers with `status`.
    async fn server(status: u16) -> (String, tokio::sync::mpsc::UnboundedReceiver<String>) {
        use axum::http::{HeaderMap, StatusCode};
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let handler = move |headers: HeaderMap, body: String| async move {
            let kind = headers["content-type"].to_str().unwrap().to_string();
            tx.send(format!("{kind} {body}")).unwrap();
            (StatusCode::from_u16(status).unwrap(), [("location", "/otra")])
        };
        let app = axum::Router::new().route("/baja", axum::routing::post(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/baja", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, rx)
    }

    fn service() -> Service {
        Service::in_memory(std::sync::Arc::new(rustlook_secrets::MemorySecrets::default())).unwrap()
    }

    #[tokio::test]
    async fn one_click_request() {
        let svc = service().with_insecure_tls_for_tests();
        let (url, mut requests) = server(202).await;
        svc.unsubscribe_one_click(&url).await.unwrap();
        assert_eq!(
            requests.recv().await.unwrap(),
            "application/x-www-form-urlencoded List-Unsubscribe=One-Click"
        );
        for status in [302, 500] {
            let (url, _requests) = server(status).await;
            let e = svc.unsubscribe_one_click(&url).await.unwrap_err();
            assert!(e.to_string().contains(&status.to_string()), "{e}");
        }
    }

    #[tokio::test]
    async fn one_click_does_not_reach_the_local_network() {
        let (url, mut requests) = server(200).await;
        assert!(service().unsubscribe_one_click(&url).await.is_err());
        assert!(requests.try_recv().is_err());
    }
}
