// SPDX-License-Identifier: GPL-3.0-or-later
//! Noticias: suscribirse a canales RSS/Atom, comprobarlos y caducar lo viejo.

use crate::{Error, Result, Service};
use chrono::{Duration, Utc};
use futures_util::StreamExt;
use rustlook_core::{Feed, FeedRefresh, validate_feed_url};
use rustlook_feeds::OpmlFeed;
use rustlook_store::{FeedMeta, NewFeedItem};

/// Tamaño máximo de un canal o página (los canales grandes rondan 1-2 MB).
const MAX_BYTES: usize = 10 * 1024 * 1024;
/// Canales comprobados a la vez.
const PARALLEL: usize = 4;
const USER_AGENT: &str =
    concat!("Rustlook/", env!("CARGO_PKG_VERSION"), " (+https://github.com/valenciaj/Rustlook)");

enum Fetched {
    NotModified,
    Body { bytes: Vec<u8>, url: String, etag: Option<String>, last_modified: Option<String> },
}

fn err(e: impl std::fmt::Display) -> Error {
    Error::Action(e.to_string())
}

/// Resultado de importar una lista OPML.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct OpmlImport {
    pub added: u32,
    /// Ya estabas suscrito.
    pub skipped: u32,
    /// Direcciones no válidas.
    pub invalid: Vec<String>,
}

impl Service {
    fn http(&self) -> reqwest::Client {
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(std::time::Duration::from_secs(30))
            .danger_accept_invalid_certs(self.insecure_tls)
            .build()
            .unwrap_or_default()
    }

    async fn fetch(
        &self,
        url: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<Fetched> {
        use reqwest::header;
        let mut req = self.http().get(url).header(
            header::ACCEPT,
            "application/rss+xml, application/atom+xml, application/feed+json, \
             application/xml;q=0.9, text/xml;q=0.9, text/html;q=0.8, */*;q=0.5",
        );
        if let Some(e) = etag {
            req = req.header(header::IF_NONE_MATCH, e);
        }
        if let Some(m) = last_modified {
            req = req.header(header::IF_MODIFIED_SINCE, m);
        }
        let mut resp = req.send().await.map_err(|e| err(format!("no se pudo descargar: {e}")))?;
        if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(Fetched::NotModified);
        }
        if !resp.status().is_success() {
            return Err(err(format!("el servidor respondió {}", resp.status())));
        }
        let h = |n: header::HeaderName| {
            resp.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string)
        };
        let (etag, last_modified) = (h(header::ETAG), h(header::LAST_MODIFIED));
        let url = resp.url().to_string();
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(err)? {
            if bytes.len() + chunk.len() > MAX_BYTES {
                return Err(err("el canal es demasiado grande (más de 10 MB)"));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(Fetched::Body { bytes, url, etag, last_modified })
    }

    /// Se suscribe a un canal. `url` puede ser el canal o una página web que lo
    /// anuncie. Lo descarga en el momento.
    pub async fn subscribe_feed(&self, url: &str, folder: Option<&str>) -> Result<Feed> {
        let url = validate_feed_url(url)?;
        if let Some(f) = self.store().feed_by_url(&url)? {
            return Err(rustlook_store::Error::Conflict(format!(
                "ya estás suscrito a {}",
                f.title
            ))
            .into());
        }
        let Fetched::Body { mut bytes, url: mut final_url, mut etag, mut last_modified } =
            self.fetch(&url, None, None).await?
        else {
            return Err(err("el servidor no devolvió nada"));
        };
        if !rustlook_feeds::looks_like_feed(&bytes) {
            let html = String::from_utf8_lossy(&bytes).into_owned();
            let Some(found) = rustlook_feeds::discover(&html, &final_url).into_iter().next() else {
                return Err(err("esa página no anuncia ningún canal RSS ni Atom"));
            };
            let Fetched::Body { bytes: b, url: u, etag: e, last_modified: m } =
                self.fetch(&found, None, None).await?
            else {
                return Err(err("el servidor no devolvió nada"));
            };
            (bytes, final_url, etag, last_modified) = (b, u, e, m);
        }
        let parsed = rustlook_feeds::parse(&bytes, &final_url).map_err(err)?;
        // La dirección con la que se queda es la del canal (tras redirecciones).
        let feed = {
            let store = self.store();
            if let Some(f) = store.feed_by_url(&final_url)? {
                return Err(rustlook_store::Error::Conflict(format!(
                    "ya estás suscrito a {}",
                    f.title
                ))
                .into());
            }
            store.add_feed(&final_url, &parsed.title, folder)?
        };
        self.save_parsed(feed.id, parsed, etag, last_modified)?;
        self.expire_feed_items()?;
        Ok(self.store().feed(feed.id)?)
    }

    fn save_parsed(
        &self,
        id: i64,
        p: rustlook_feeds::Parsed,
        etag: Option<String>,
        last_modified: Option<String>,
    ) -> Result<u32> {
        let meta = FeedMeta {
            title: p.title,
            site_url: p.site_url,
            description: p.description,
            etag,
            last_modified,
        };
        let items: Vec<NewFeedItem> = p
            .items
            .into_iter()
            .map(|i| NewFeedItem {
                guid: i.guid,
                title: i.title,
                link: i.link,
                author: i.author,
                published: i.published,
                content: i.content,
            })
            .collect();
        Ok(self.store().save_feed_fetch(id, &meta, &items, Utc::now())?)
    }

    /// Comprueba un canal. Los fallos se apuntan en el canal y se devuelven en `error`.
    pub async fn refresh_feed(&self, id: i64) -> Result<FeedRefresh> {
        let feed = self.store().feed(id)?;
        let (etag, lm) = self.store().feed_http_state(id)?;
        let res = async {
            match self.fetch(&feed.url, etag.as_deref(), lm.as_deref()).await? {
                Fetched::NotModified => Ok(None),
                Fetched::Body { bytes, url, etag, last_modified } => {
                    let p = rustlook_feeds::parse(&bytes, &url).map_err(err)?;
                    self.save_parsed(id, p, etag, last_modified).map(Some)
                }
            }
        }
        .await;
        let mut out = FeedRefresh { feed_id: id, ..Default::default() };
        match res {
            Ok(Some(n)) => out.new_items = n,
            Ok(None) => {
                out.not_modified = true;
                // Solo apunta la hora: el canal no ha cambiado.
                self.store().touch_feed(id, Utc::now())?;
            }
            Err(e) => {
                let msg = e.to_string();
                self.store().set_feed_error(id, &msg, Utc::now())?;
                out.error = Some(msg);
            }
        }
        Ok(out)
    }

    async fn refresh_many(&self, ids: Vec<i64>) -> Result<Vec<FeedRefresh>> {
        let out: Vec<Result<FeedRefresh>> = futures_util::stream::iter(ids)
            .map(|id| self.refresh_feed(id))
            .buffer_unordered(PARALLEL)
            .collect()
            .await;
        let out = out.into_iter().collect::<Result<Vec<_>>>()?;
        self.expire_feed_items()?;
        Ok(out)
    }

    /// Comprueba todos los canales (también los pausados: es a mano).
    pub async fn refresh_all_feeds(&self) -> Result<Vec<FeedRefresh>> {
        let ids = self.store().feeds()?.into_iter().map(|f| f.id).collect();
        self.refresh_many(ids).await
    }

    /// Comprueba todos los canales que no están en pausa (al arrancar).
    pub async fn refresh_active_feeds(&self) -> Result<Vec<FeedRefresh>> {
        let ids = self.store().feeds()?.into_iter().filter(|f| !f.paused).map(|f| f.id).collect();
        self.refresh_many(ids).await
    }

    /// Comprueba los canales a los que les toca según sus minutos o los generales.
    pub async fn refresh_due_feeds(&self) -> Result<Vec<FeedRefresh>> {
        let every = self.settings().feeds.update_minutes;
        let now = Utc::now();
        let ids = self
            .store()
            .feeds()?
            .into_iter()
            .filter(|f| !f.paused)
            .filter(|f| {
                let minutes = f.update_minutes.unwrap_or(every);
                minutes > 0
                    && f.last_checked.is_none_or(|t| {
                        now - t >= Duration::minutes(minutes as i64) - Duration::seconds(30)
                    })
            })
            .map(|f| f.id)
            .collect();
        self.refresh_many(ids).await
    }

    /// Aplica «guardar N días» y «como mucho N por canal». Devuelve cuántas quitó.
    pub fn expire_feed_items(&self) -> Result<u32> {
        let c = self.settings().feeds;
        let store = self.store();
        let mut n = 0;
        if c.keep_days > 0 {
            let before = Utc::now() - Duration::days(c.keep_days as i64);
            n += store.expire_feed_items(before, !c.keep_unread)?;
        }
        if c.max_items > 0 {
            n += store.trim_feed_items(c.max_items)?;
        }
        Ok(n)
    }

    /// Añade los canales de una lista OPML (sin descargarlos: se comprueban luego).
    pub fn import_opml(&self, text: &str) -> Result<OpmlImport> {
        let list = rustlook_feeds::parse_opml(text).map_err(err)?;
        let mut out = OpmlImport::default();
        let store = self.store();
        for f in list {
            let Ok(url) = validate_feed_url(&f.xml_url) else {
                out.invalid.push(f.xml_url);
                continue;
            };
            match store.add_feed(&url, &f.title, f.folder.as_deref()) {
                Ok(_) => out.added += 1,
                Err(rustlook_store::Error::Conflict(_)) => out.skipped += 1,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(out)
    }

    /// Lista OPML con todos los canales y sus carpetas.
    pub fn export_opml(&self) -> Result<String> {
        let feeds: Vec<OpmlFeed> = self
            .store()
            .feeds()?
            .into_iter()
            .map(|f| OpmlFeed {
                title: f.title,
                xml_url: f.url,
                html_url: f.site_url,
                folder: f.folder,
            })
            .collect();
        Ok(rustlook_feeds::write_opml("Noticias de Rustlook", &feeds))
    }
}

#[cfg(test)]
#[path = "feeds_tests.rs"]
mod tests;
