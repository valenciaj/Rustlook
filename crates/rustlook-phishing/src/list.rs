// SPDX-License-Identifier: GPL-3.0-or-later
//! List of dangerous sites and pages, kept as short hashes: it takes a tenth of the text, and it
//! can be searched as it is. The links of a message are looked up here, on the computer.
//!
//! The file is [`MAGIC`] followed by the sorted hashes. `examples/build_list.rs` makes it.

use crate::domains::registrable;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use url::Url;

const MAGIC: &[u8; 8] = b"RLKBAD1\n";
/// Enough for a list of a million not to match an innocent link by chance.
const SIZE: usize = 6;
type Hash = [u8; SIZE];

/// Sites where anyone can publish: one bad page says nothing about the rest, so a listed site
/// that belongs to one of these is left out. (Those that give each user a domain, such as
/// `github.io`, are already told apart by the list of public suffixes.)
const SHARED: [&str; 24] = [
    "amazonaws.com",
    "bing.com",
    "bit.ly",
    "canva.com",
    "discord.com",
    "dropbox.com",
    "facebook.com",
    "forms.gle",
    "github.com",
    "goo.gl",
    "google.com",
    "googleapis.com",
    "instagram.com",
    "linkedin.com",
    "live.com",
    "microsoft.com",
    "notion.so",
    "office.com",
    "sharepoint.com",
    "t.co",
    "telegram.me",
    "tinyurl.com",
    "windows.net",
    "youtube.com",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DangerousList(Vec<u8>);

fn hash(kind: &str, value: &str) -> Hash {
    let digest = Sha256::new().chain_update(kind).chain_update([0]).chain_update(value).finalize();
    std::array::from_fn(|i| digest[i])
}

fn site(host: &str) -> Hash {
    hash("site", host.strip_prefix("www.").unwrap_or(host))
}

/// The address without what does not change the page. `query`: with what follows the `?`.
fn page(url: &Url, query: bool) -> Option<Hash> {
    let host = url.host_str()?;
    let mut key = host.strip_prefix("www.").unwrap_or(host).to_string();
    if let Some(port) = url.port() {
        key.push_str(&format!(":{port}"));
    }
    key.push_str(url.path().trim_end_matches('/'));
    if let Some(q) = url.query().filter(|_| query) {
        key.push('?');
        key.push_str(q);
    }
    Some(hash("page", &key))
}

fn web(url: &str) -> Option<Url> {
    Url::parse(url.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https"))
}

fn is_shared(host: &str) -> bool {
    let belongs =
        |s: &&str| host.strip_suffix(*s).is_some_and(|h| h.is_empty() || h.ends_with('.'));
    SHARED.iter().any(belongs)
}

impl DangerousList {
    /// Makes the list from addresses of pages and names of sites, ignoring what is neither.
    pub fn build<'a>(
        pages: impl IntoIterator<Item = &'a str>,
        sites: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let pages = pages.into_iter().filter_map(|p| page(&web(p)?, true));
        let sites = sites.into_iter().filter_map(|s| {
            let url = web(&format!("http://{}", s.trim()))?;
            let host = url.host_str().filter(|h| !is_shared(h) && url.path() == "/")?;
            Some(site(host))
        });
        let all: BTreeSet<Hash> = pages.chain(sites).collect();
        Self(MAGIC.iter().copied().chain(all.into_iter().flatten()).collect())
    }

    /// Reads a file made with [`DangerousList::as_bytes`]. `None` if it is not one.
    pub fn from_bytes(data: Vec<u8>) -> Option<Self> {
        let hashes = data.strip_prefix(MAGIC)?;
        let sorted = hashes.as_chunks::<SIZE>().0.is_sorted();
        (hashes.len().is_multiple_of(SIZE) && sorted).then_some(Self(data))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    fn hashes(&self) -> &[Hash] {
        self.0[MAGIC.len()..].as_chunks().0
    }

    pub fn len(&self) -> usize {
        self.hashes().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Is this page, or the site it is in, in the list?
    pub fn contains(&self, url: &Url) -> bool {
        let has = |h: Hash| self.hashes().binary_search(&h).is_ok();
        let Some(host) = url.host_str() else { return false };
        // Links in mail often carry who they were sent to: `/login?id=ana`.
        let without_query = !is_shared(host) && url.query().is_some();
        if page(url, true).is_some_and(has) || without_query && page(url, false).is_some_and(has) {
            return true;
        }
        // The site and those it belongs to, up to the part that someone registers.
        let top = registrable(host).unwrap_or_else(|| host.to_string());
        let mut name = host;
        loop {
            if has(site(name)) {
                return true;
            }
            match name.split_once('.') {
                Some((_, parent)) if name != top && parent.len() >= top.len() => name = parent,
                _ => return false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> DangerousList {
        DangerousList::build(
            [
                "https://hacked.example.com/wp/login/",
                "http://example.org/a?id=1",
                "https://bit.ly/bad",
                "https://docs.google.com/forms/x",
                "ftp://example.net/",
                "nonsense",
            ],
            [
                "evil.com",
                "www.bad.co.uk",
                "me.github.io",
                "docs.google.com",
                "t.co",
                "203.0.113.7",
                "",
            ],
        )
    }

    #[test]
    fn finds_pages_and_sites() {
        let list = list();
        let has = |u: &str| list.contains(&Url::parse(u).unwrap());
        for bad in [
            "http://hacked.example.com/wp/login?user=ana#top",
            "https://www.example.org/a?id=1",
            "https://bit.ly/bad",
            "https://evil.com/",
            "https://a.b.EVIL.com/x",
            "http://bad.co.uk",
            "https://me.github.io/page",
            "http://203.0.113.7/x",
        ] {
            assert!(has(bad), "{bad}");
        }
        for good in [
            "https://hacked.example.com/",
            "https://example.org/a?id=2",
            "https://example.org/a",
            "https://bit.ly/good",
            "https://bit.ly/bad?x",
            "https://t.co/abc",
            "https://docs.google.com/forms/y",
            "https://notevil.com/",
            "https://other.github.io/",
            "https://co.uk/",
            "mailto:ana@evil.com",
        ] {
            assert!(!has(good), "{good}");
        }
    }

    #[test]
    fn goes_through_a_file() {
        let list = list();
        assert_eq!(list.len(), 8);
        assert_eq!(DangerousList::from_bytes(list.as_bytes().to_vec()), Some(list.clone()));
        assert_eq!(DangerousList::from_bytes(b"<html>404".to_vec()), None);
        let mut cut = list.as_bytes().to_vec();
        cut.pop();
        assert_eq!(DangerousList::from_bytes(cut), None);
    }
}
