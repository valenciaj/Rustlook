// SPDX-License-Identifier: GPL-3.0-or-later
//! Noticias (RSS y Atom), como en Thunderbird:
//!
//! - [`parse`] lee RSS 0.9x/1.0/2.0, Atom y JSON Feed. El HTML de cada noticia sale
//!   ya saneado (sin scripts ni formularios).
//! - [`discover`] encuentra los canales que anuncia una página web
//!   (`<link rel="alternate" type="application/rss+xml">`).
//! - [`parse_opml`] y [`write_opml`] importan y exportan listas de canales.

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

mod opml;
pub use opml::{OpmlFeed, parse_opml, write_opml};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no es un canal RSS ni Atom: {0}")]
    NotAFeed(String),
    #[error("OPML no válido: {0}")]
    Opml(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Canal leído.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub title: String,
    /// Página web del canal.
    pub site_url: Option<String>,
    pub description: String,
    pub items: Vec<Item>,
}

/// Una noticia.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Identificador estable dentro del canal (guid/id, o una huella si no lo trae).
    pub guid: String,
    pub title: String,
    pub link: Option<String>,
    pub author: Option<String>,
    pub published: Option<DateTime<Utc>>,
    /// HTML saneado (contenido completo o, si no lo hay, el resumen).
    pub content: String,
}

fn hash(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

fn to_utc(z: &jiff::ZonedDateTime) -> Option<DateTime<Utc>> {
    let t = z.timestamp();
    DateTime::from_timestamp(t.as_second(), t.subsec_nanosecond().max(0) as u32)
}

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Quita las etiquetas HTML de un título (algunos canales las ponen).
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut inside = false;
    for c in s.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => inside = false,
            c if !inside => out.push(c),
            _ => {}
        }
    }
    clean(&out)
}

/// Escapa texto para meterlo en HTML.
pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn is_html(mime: &str) -> bool {
    mime.contains("html") || mime.contains("xml")
}

/// Lee un canal. `url` es su dirección: sirve para resolver enlaces relativos.
pub fn parse(bytes: &[u8], url: &str) -> Result<Parsed> {
    let parser = feed_rs::parser::Builder::new()
        .base_uri(Some(url))
        // Sin enlace ni título no hay huella estable: se calcula luego con el contenido.
        .id_generator(|links, title, _| match (links.first(), title) {
            (Some(l), t) => hash(&[&l.href, t.as_ref().map_or("", |t| t.content.as_str())]),
            (None, Some(t)) => hash(&["", &t.content]),
            (None, None) => String::new(),
        })
        .sanitize_content(true)
        .build();
    let feed = parser.parse(bytes).map_err(|e| Error::NotAFeed(e.to_string()))?;
    let site_url = feed
        .links
        .iter()
        .find(|l| l.rel.as_deref().is_none_or(|r| r == "alternate"))
        .map(|l| l.href.clone());
    let items = feed
        .entries
        .into_iter()
        .map(|e| {
            let link = e
                .links
                .iter()
                .find(|l| l.rel.as_deref().is_none_or(|r| r == "alternate"))
                .or(e.links.first())
                .map(|l| l.href.clone());
            let content = match (e.content.and_then(|c| c.body), e.summary) {
                (Some(body), _) if !body.trim().is_empty() => body,
                (_, Some(s)) if is_html(s.content_type.as_str()) => s.content,
                (_, Some(s)) => format!("<p>{}</p>", escape_html(&s.content)),
                _ => String::new(),
            };
            let title = e.title.map(|t| strip_tags(&t.content)).unwrap_or_default();
            let guid = if e.id.trim().is_empty() {
                hash(&["sin-id", &content])
            } else {
                e.id.trim().to_string()
            };
            let author = e
                .authors
                .iter()
                .filter_map(|p| p.name.as_deref().or(p.email.as_deref()))
                .map(clean)
                .find(|n| !n.is_empty());
            Item {
                guid,
                title,
                link,
                author,
                published: e.published.or(e.updated).as_ref().and_then(to_utc),
                content,
            }
        })
        .collect();
    Ok(Parsed {
        title: feed.title.map(|t| strip_tags(&t.content)).unwrap_or_default(),
        site_url,
        description: feed.description.map(|t| strip_tags(&t.content)).unwrap_or_default(),
        items,
    })
}

/// ¿Parece un canal (y no una página web)?
pub fn looks_like_feed(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with('{') {
        return head.contains("jsonfeed.org");
    }
    ["<rss", "<feed", "<rdf:rdf", "<rdf "].iter().any(|t| head.contains(t))
        && !head.contains("<html")
}

/// Atributo `name="valor"` (o con comillas simples) de una etiqueta HTML.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let start = from + i;
        from = start + name.len();
        let before_ok = start == 0 || lower.as_bytes()[start - 1].is_ascii_whitespace();
        let rest = lower[from..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let off = tag.len() - rest.len() + 1;
        let v = tag[off..].trim_start();
        let (q, v) = match v.chars().next()? {
            q @ ('"' | '\'') => (q, &v[1..]),
            _ => (' ', v),
        };
        let end =
            v.find(|c: char| c == q || (q == ' ' && (c == '>' || c == '/'))).unwrap_or(v.len());
        return Some(v[..end].replace("&amp;", "&"));
    }
    None
}

/// Canales que anuncia una página web, con su dirección absoluta.
pub fn discover(html: &str, page_url: &str) -> Vec<String> {
    let base = url::Url::parse(page_url).ok();
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<link") {
        let start = from + i;
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        from = end;
        let tag = &html[start..end];
        let rel = attr(tag, "rel").unwrap_or_default().to_ascii_lowercase();
        let ty = attr(tag, "type").unwrap_or_default().to_ascii_lowercase();
        let feed_type = ["application/rss+xml", "application/atom+xml", "application/feed+json"]
            .contains(&ty.trim());
        if !rel.split_whitespace().any(|r| r == "alternate") || !feed_type {
            continue;
        }
        let Some(href) = attr(tag, "href") else { continue };
        let abs = match &base {
            Some(b) => b.join(href.trim()).map(|u| u.to_string()).unwrap_or(href),
            None => href,
        };
        if !out.contains(&abs) {
            out.push(abs);
        }
    }
    out
}

#[cfg(test)]
mod tests;
