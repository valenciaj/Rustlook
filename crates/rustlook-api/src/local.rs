// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeps web pages away from the API in local mode, where there is no token.
//!
//! The browser of the user can reach 127.0.0.1 on behalf of any page they visit, in two ways:
//!
//! - With DNS rebinding: a domain of the attacker starts resolving to 127.0.0.1, so for the
//!   browser the API belongs to the page. `Host` still has the name of the domain.
//! - With a plain request to `http://127.0.0.1:8765`: the page cannot read the answer, but the
//!   request arrives. The browser says where it comes from in `Origin` and `Sec-Fetch-Site`.
//!
//! Programs that are not browsers do not send the last two, and use a local `Host`.

use axum::http::{HeaderMap, Uri, header, uri::Authority};
use std::net::IpAddr;

/// Whether the request comes from this computer and not from a web page of another site.
pub(crate) fn is_local(uri: &Uri, headers: &HeaderMap) -> bool {
    // HTTP/2 and requests with an absolute address carry the host in the address.
    uri.host().is_none_or(is_loopback)
        && headers.get_all(header::HOST).iter().all(|v| {
            v.to_str()
                .ok()
                .and_then(|v| v.parse::<Authority>().ok())
                .is_some_and(|a| is_loopback(a.host()))
        })
        && headers.get_all(header::ORIGIN).iter().all(|v| {
            // `null` (a sandboxed frame, a local file) has no host: it is not trusted.
            v.to_str()
                .ok()
                .and_then(|v| v.parse::<Uri>().ok())
                .is_some_and(|u| u.scheme().is_some() && u.host().is_some_and(is_loopback))
        })
        && headers.get_all("sec-fetch-site").iter().all(|v| v != "cross-site")
}

/// `localhost` or a loopback address. Any port is fine: it changes with an SSH tunnel.
fn is_loopback(host: &str) -> bool {
    let ip = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    host.eq_ignore_ascii_case("localhost") || ip.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::state;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    fn local(uri: &str, headers: &[(&'static str, &str)]) -> bool {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.append(*name, value.parse().unwrap());
        }
        is_local(&uri.parse().unwrap(), &map)
    }

    #[test]
    fn hosts() {
        for host in ["127.0.0.1:8765", "localhost:8765", "LocalHost", "[::1]:9000", "127.0.0.2"] {
            assert!(local("/", &[("host", host)]), "{host}");
        }
        for host in [
            "evil.example:8765",
            "localhost.evil.example",
            "127.0.0.1.evil.example",
            "localhost@evil.example",
            "192.168.1.10:8765",
            "0.0.0.0:8765",
            "",
        ] {
            assert!(!local("/", &[("host", host)]), "{host}");
        }
        assert!(!local("/", &[("host", "localhost"), ("host", "evil.example")]));
        assert!(!local("http://evil.example/v1", &[("host", "localhost")]));
        assert!(local("http://localhost:8765/v1", &[]));
    }

    #[test]
    fn origins() {
        let host = ("host", "127.0.0.1:8765");
        assert!(local("/", &[host, ("origin", "http://localhost:3000")]));
        for origin in ["https://evil.example", "null", "http://localhost.evil.example", "localhost"]
        {
            assert!(!local("/", &[host, ("origin", origin)]), "{origin}");
        }
        assert!(!local("/", &[host, ("sec-fetch-site", "cross-site")]));
        // Typed by the user in the address bar.
        assert!(local("/", &[host, ("sec-fetch-site", "none")]));
    }

    async fn status(require_token: bool, headers: &[(&str, &str)]) -> StatusCode {
        let mut req = Request::get("/v1/accounts");
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let app = crate::router(state(require_token));
        app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap().status()
    }

    #[tokio::test]
    async fn web_pages_are_rejected_only_without_a_token() {
        let evil = ("host", "evil.example");
        let token = ("authorization", "Bearer t0k3n");
        assert_eq!(status(false, &[("host", "127.0.0.1:8765")]).await, StatusCode::OK);
        assert_eq!(status(false, &[evil]).await, StatusCode::FORBIDDEN);
        assert_eq!(
            status(false, &[evil, ("authorization", "Bearer no")]).await,
            StatusCode::FORBIDDEN
        );
        // Behind a proxy with its own name, a token shows that the user allowed it.
        assert_eq!(status(false, &[evil, token]).await, StatusCode::OK);
        assert_eq!(status(true, &[("host", "mail.example"), token]).await, StatusCode::OK);
        assert_eq!(status(true, &[("host", "127.0.0.1")]).await, StatusCode::UNAUTHORIZED);
    }
}
