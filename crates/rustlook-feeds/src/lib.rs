// SPDX-License-Identifier: GPL-3.0-or-later
//! News (RSS and Atom), as in Thunderbird:
//!
//! - [`parse`] reads RSS 0.9x/1.0/2.0, Atom and JSON Feed. The HTML of each item comes out
//!   already sanitised (no scripts or forms).
//! - [`discover`] finds the feeds announced by a web page
//!   (`<link rel="alternate" type="application/rss+xml">`).
//! - [`parse_opml`] and [`write_opml`] import and export feed lists.

use chrono::{DateTime, Utc};
use rustlook_i18n::trf;
use sha2::{Digest, Sha256};

mod opml;
pub use opml::{OpmlFeed, parse_opml, write_opml};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", trf!("not an RSS or Atom feed: {0}", .0))]
    NotAFeed(String),
    #[error("{}", trf!("invalid OPML: {0}", .0))]
    Opml(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Parsed feed.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub title: String,
    /// The feed's web page.
    pub site_url: Option<String>,
    pub description: String,
    pub items: Vec<Item>,
}

/// A news item.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Stable identifier within the feed (guid/id, or a fingerprint if there is none).
    pub guid: String,
    pub title: String,
    pub link: Option<String>,
    pub author: Option<String>,
    pub published: Option<DateTime<Utc>>,
    /// Sanitised HTML (full content or, if there is none, the summary).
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

/// Strips the HTML tags from a title (some feeds include them).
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

/// Escapes text to embed it in HTML.
pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn is_html(mime: &str) -> bool {
    mime.contains("html") || mime.contains("xml")
}

/// Reads a feed. `url` is its address: used to resolve relative links.
pub fn parse(bytes: &[u8], url: &str) -> Result<Parsed> {
    let parser = feed_rs::parser::Builder::new()
        .base_uri(Some(url))
        // Without a link or title there is no stable fingerprint: it is computed later from the
        // content.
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
                // Stored in existing databases: do not change the prefix.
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

/// Does it look like a feed (and not a web page)?
pub fn looks_like_feed(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with('{') {
        return head.contains("jsonfeed.org");
    }
    ["<rss", "<feed", "<rdf:rdf", "<rdf "].iter().any(|t| head.contains(t))
        && !head.contains("<html")
}

/// `name="value"` attribute (or with single quotes) of an HTML tag.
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

/// Feeds announced by a web page, with their absolute address.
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
