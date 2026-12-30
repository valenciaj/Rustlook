// SPDX-License-Identifier: GPL-3.0-or-later
//! How much to distrust a link of a message, for the colour its address is shown in.
//!
//! The whole list of dangerous sites is downloaded and searched here, so nobody learns which links
//! the user receives. It comes from <https://github.com/Phishing-Database/Phishing.Database> (MIT),
//! whose authors ask applications to give out their own copy: `.github/workflows/phishing-list.yml`
//! makes it every day.

use crate::{Error, Result, Service};
use reqwest::{StatusCode, Url, header};
use rustlook_core::links::LinkRisk;
use rustlook_phishing::DangerousList;
use std::path::PathBuf;
use std::time::Duration;

const LIST_URL: &str =
    "https://raw.githubusercontent.com/valenciaj/Rustlook/phishing-list/dangerous-sites.bin";
const LIST_FILE: &str = "dangerous-sites.bin";
/// The `ETag` of the file, not to download it again if it has not changed.
const TAG_FILE: &str = "dangerous-sites.etag";
const MAX_BYTES: usize = 32 * 1024 * 1024;

fn failed(e: impl std::fmt::Display) -> Error {
    Error::Action(e.to_string())
}

impl Service {
    /// How much to distrust a link of a message sent from `from`.
    pub fn link_risk(&self, from: &str, link: &str) -> LinkRisk {
        let reading = self.settings().reading;
        // The view may leave out `http://`.
        let url = match Url::parse(link) {
            Ok(u) if u.has_host() || u.scheme() == "mailto" => Ok(u),
            _ => Url::parse(&format!("http://{link}")),
        };
        let Ok(url) = url else { return LinkRisk::None };
        let list = self.dangerous_sites.read().unwrap_or_else(|e| e.into_inner());
        if reading.dangerous_sites && list.as_ref().is_some_and(|l| l.contains(&url)) {
            LinkRisk::Dangerous
        } else if reading.phishing_warnings && rustlook_phishing::leaves_site(from, &url) {
            LinkRisk::OtherSite
        } else {
            LinkRisk::None
        }
    }

    fn list_file(&self, name: &str) -> Result<PathBuf> {
        Ok(self.store().file().ok_or(Error::NoDataDir)?.with_file_name(name))
    }

    /// Reads the list stored by an earlier download, if there is one.
    pub fn load_dangerous_sites(&self) -> Result<()> {
        let data = match std::fs::read(self.list_file(LIST_FILE)?) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(failed(e)),
        };
        // A damaged one is downloaded again.
        let list = DangerousList::from_bytes(data);
        *self.dangerous_sites.write().unwrap_or_else(|e| e.into_inner()) = list;
        Ok(())
    }

    /// Brings the list up to date, unless the user does not want it. Returns whether it changed.
    pub async fn update_dangerous_sites(&self) -> Result<bool> {
        if !self.settings().reading.dangerous_sites {
            return Ok(false);
        }
        self.update_dangerous_sites_from(LIST_URL).await
    }

    async fn update_dangerous_sites_from(&self, url: &str) -> Result<bool> {
        let (file, tag_file) = (self.list_file(LIST_FILE)?, self.list_file(TAG_FILE)?);
        let loaded = self.dangerous_sites.read().unwrap_or_else(|e| e.into_inner()).is_some();
        let mut request = reqwest::Client::builder()
            .user_agent(concat!("Rustlook/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(failed)?
            .get(url);
        if let Some(tag) = std::fs::read_to_string(&tag_file).ok().filter(|_| loaded) {
            request = request.header(header::IF_NONE_MATCH, tag);
        }
        let mut answer = request.send().await.map_err(failed)?;
        if answer.status() == StatusCode::NOT_MODIFIED {
            return Ok(false);
        }
        if !answer.status().is_success() {
            return Err(failed(answer.status()));
        }
        let tag =
            answer.headers().get(header::ETAG).and_then(|t| t.to_str().ok()).map(String::from);
        let mut data = Vec::new();
        while let Some(part) = answer.chunk().await.map_err(failed)? {
            if data.len() + part.len() > MAX_BYTES {
                return Err(failed("the list of dangerous sites is too large"));
            }
            data.extend_from_slice(&part);
        }
        let list = DangerousList::from_bytes(data)
            .filter(|l| !l.is_empty())
            .ok_or_else(|| failed("that is not a list of dangerous sites"))?;
        // Without the tag first: if this is interrupted, the list is downloaded again.
        let _ = std::fs::remove_file(&tag_file);
        let part = file.with_extension("part");
        std::fs::write(&part, list.as_bytes()).map_err(failed)?;
        std::fs::rename(&part, &file).map_err(failed)?;
        if let Some(tag) = tag {
            std::fs::write(&tag_file, tag).map_err(failed)?;
        }
        tracing::info!(entries = list.len(), "list of dangerous sites updated");
        *self.dangerous_sites.write().unwrap_or_else(|e| e.into_inner()) = Some(list);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;
    use axum::routing::get;
    use rustlook_secrets::MemorySecrets;
    use std::sync::Arc;

    async fn serve() -> String {
        let list = DangerousList::build(["https://example.org/bad"], ["evil.com"]);
        let answer = move |headers: HeaderMap| {
            let list = list.as_bytes().to_vec();
            async move {
                let known = headers.get("if-none-match").is_some_and(|t| t == "\"one\"");
                let status = if known { StatusCode::NOT_MODIFIED } else { StatusCode::OK };
                (status, [("etag", "\"one\"")], if known { Vec::new() } else { list })
            }
        };
        let app = axum::Router::new()
            .route("/list", get(answer))
            .route("/page", get(|| async { "<html>" }));
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(server, app).await.unwrap() });
        url
    }

    #[tokio::test]
    async fn marks_links() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let svc = Service::open(dir.path(), secrets.clone()).await.unwrap();
        let risk = |svc: &Service, link: &str| svc.link_risk("ana@example.com", link);
        assert_eq!(risk(&svc, "https://www.example.com/"), LinkRisk::None);
        assert_eq!(risk(&svc, "https://evil.com/"), LinkRisk::OtherSite, "there is no list yet");

        let server = serve().await;
        let from = |path: &str| format!("{server}/{path}");
        assert!(svc.update_dangerous_sites_from(&from("page")).await.is_err());
        assert!(svc.update_dangerous_sites_from(&from("missing")).await.is_err());
        assert!(svc.update_dangerous_sites_from(&from("list")).await.unwrap());
        assert!(!svc.update_dangerous_sites_from(&from("list")).await.unwrap(), "not again");
        assert!(svc.update_dangerous_sites_from(&from("page")).await.is_err());

        for link in ["https://evil.com/", "evil.com/x", "https://example.org/bad?id=ana"] {
            assert_eq!(risk(&svc, link), LinkRisk::Dangerous, "{link}");
        }
        assert_eq!(risk(&svc, "https://example.org/"), LinkRisk::OtherSite);
        assert_eq!(risk(&svc, "example.com"), LinkRisk::None);
        assert_eq!(risk(&svc, "mailto:luis@example.org"), LinkRisk::None);
        drop(svc);

        let svc = Service::open(dir.path(), secrets).await.unwrap();
        svc.load_dangerous_sites().unwrap();
        assert_eq!(risk(&svc, "https://evil.com/"), LinkRisk::Dangerous);
        let mut c = svc.settings();
        c.reading.dangerous_sites = false;
        c.reading.phishing_warnings = false;
        *svc.settings.write().unwrap() = c;
        assert_eq!(risk(&svc, "https://evil.com/"), LinkRisk::None);
        assert!(!svc.update_dangerous_sites().await.unwrap());
    }
}
