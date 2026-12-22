// SPDX-License-Identifier: GPL-3.0-or-later
//! News: RSS/Atom feeds and their items, as in Thunderbird.

use chrono::{DateTime, Utc};
use rustlook_i18n::trf;
use serde::{Deserialize, Serialize};

/// Subscribed feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feed {
    pub id: i64,
    /// Feed address (RSS, Atom or JSON Feed).
    pub url: String,
    pub title: String,
    /// The feed's web page.
    pub site_url: Option<String>,
    pub description: String,
    /// Folder it is grouped under in the sidebar (`None` = no folder).
    pub folder: Option<String>,
    /// Minutes between checks of this feed (`None` = those in Preferences).
    pub update_minutes: Option<u32>,
    /// Not checked automatically (but it is manually).
    pub paused: bool,
    pub last_checked: Option<DateTime<Utc>>,
    /// Error from the last check.
    pub last_error: Option<String>,
    pub unread: u32,
    pub total: u32,
}

/// Feed data the user can change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedUpdate {
    /// Custom name (empty = the one given by the feed).
    pub title: Option<String>,
    /// `Some("")` removes the folder.
    pub folder: Option<String>,
    /// `Some(0)` goes back to the minutes in Preferences.
    pub update_minutes: Option<u32>,
    pub paused: Option<bool>,
    pub url: Option<String>,
}

/// Feed item (news).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedItem {
    pub id: i64,
    pub feed_id: i64,
    pub title: String,
    pub link: Option<String>,
    pub author: Option<String>,
    /// Publication date (or, if the feed does not give one, when it was downloaded).
    pub date: DateTime<Utc>,
    pub is_read: bool,
    pub is_starred: bool,
}

/// Which items to list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedFilter {
    #[default]
    All,
    Unread,
    Starred,
}

/// Result of checking a feed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedRefresh {
    pub feed_id: i64,
    /// New items.
    pub new_items: u32,
    /// The server said nothing had changed (ETag / Last-Modified).
    pub not_modified: bool,
    pub error: Option<String>,
}

/// Validates a feed address: http(s) only.
pub fn validate_feed_url(url: &str) -> crate::Result<String> {
    let u = url.trim();
    let u = if let Some(rest) = u.strip_prefix("feed://") {
        format!("https://{rest}")
    } else if !u.contains("://") && u.contains('.') && !u.contains(' ') {
        format!("https://{u}")
    } else {
        u.to_string()
    };
    let lower = u.to_ascii_lowercase();
    let host = lower.split_once("://").map(|(_, r)| r.split(['/', '?', '#']).next().unwrap_or(""));
    if !(lower.starts_with("http://") || lower.starts_with("https://"))
        || host.is_none_or(str::is_empty)
    {
        return Err(crate::Error::Invalid(trf!("invalid feed address: {url}", url = url)));
    }
    Ok(u)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(
            validate_feed_url(" blog.example.com/rss ").unwrap(),
            "https://blog.example.com/rss"
        );
        assert_eq!(validate_feed_url("feed://a.example/x").unwrap(), "https://a.example/x");
        assert_eq!(validate_feed_url("http://a.example").unwrap(), "http://a.example");
        assert!(validate_feed_url("file:///etc/passwd").is_err());
        assert!(validate_feed_url("https://").is_err());
        assert!(validate_feed_url("hola").is_err());
    }
}
