// SPDX-License-Identifier: GPL-3.0-or-later
//! News: RSS/Atom feeds and their items.

use crate::{Error, Result, Store};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Row, params};
use rustlook_core::{Feed, FeedFilter, FeedItem, FeedUpdate};
use rustlook_i18n::trf;

fn ts(d: DateTime<Utc>) -> String {
    d.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn parse_ts(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|d| d.to_utc())
}

/// Freshly downloaded item.
#[derive(Debug, Clone, PartialEq)]
pub struct NewFeedItem {
    pub guid: String,
    pub title: String,
    pub link: Option<String>,
    pub author: Option<String>,
    pub published: Option<DateTime<Utc>>,
    pub content: String,
}

/// What the feed says about itself on each download.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedMeta {
    pub title: String,
    pub site_url: Option<String>,
    pub description: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

const FEED_SELECT: &str =
    "SELECT f.id, f.url, COALESCE(NULLIF(f.custom_title, ''), NULLIF(f.title, ''), f.url),
    f.site_url, f.description, f.folder, f.update_minutes, f.paused, f.last_checked, f.last_error,
    (SELECT count(*) FROM feed_items i WHERE i.feed_id = f.id AND NOT i.deleted AND NOT i.is_read),
    (SELECT count(*) FROM feed_items i WHERE i.feed_id = f.id AND NOT i.deleted)
    FROM feeds f";

fn row_to_feed(r: &Row) -> rusqlite::Result<Feed> {
    Ok(Feed {
        id: r.get(0)?,
        url: r.get(1)?,
        title: r.get(2)?,
        site_url: r.get(3)?,
        description: r.get(4)?,
        folder: r.get(5)?,
        update_minutes: r.get(6)?,
        paused: r.get(7)?,
        last_checked: r.get::<_, Option<String>>(8)?.as_deref().and_then(parse_ts),
        last_error: r.get(9)?,
        unread: r.get(10)?,
        total: r.get(11)?,
    })
}

const ITEM_SELECT: &str = "SELECT id, feed_id, title, link, author,
    COALESCE(published, fetched_at), is_read, is_starred FROM feed_items";

fn row_to_item(r: &Row) -> rusqlite::Result<FeedItem> {
    let date: String = r.get(5)?;
    Ok(FeedItem {
        id: r.get(0)?,
        feed_id: r.get(1)?,
        title: r.get(2)?,
        link: r.get(3)?,
        author: r.get(4)?,
        date: parse_ts(&date).unwrap_or_default(),
        is_read: r.get(6)?,
        is_starred: r.get(7)?,
    })
}

fn folder(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

impl Store {
    /// Feeds by folder and name.
    pub fn feeds(&self) -> Result<Vec<Feed>> {
        let mut st = self.conn.prepare(&format!(
            "{FEED_SELECT} ORDER BY COALESCE(f.folder, '') COLLATE NOCASE,
             COALESCE(NULLIF(f.custom_title, ''), NULLIF(f.title, ''), f.url) COLLATE NOCASE"
        ))?;
        Ok(st.query_map([], row_to_feed)?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn feed(&self, id: i64) -> Result<Feed> {
        self.conn
            .query_row(&format!("{FEED_SELECT} WHERE f.id = ?1"), [id], row_to_feed)
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn feed_by_url(&self, url: &str) -> Result<Option<Feed>> {
        Ok(self
            .conn
            .query_row(&format!("{FEED_SELECT} WHERE f.url = ?1"), [url], row_to_feed)
            .optional()?)
    }

    /// Subscribes to a feed (not downloaded yet). `url` already validated.
    pub fn add_feed(&self, url: &str, title: &str, folder_name: Option<&str>) -> Result<Feed> {
        self.conn
            .execute(
                "INSERT INTO feeds (url, title, folder) VALUES (?1, ?2, ?3)",
                params![url, title.trim(), folder(folder_name)],
            )
            .map_err(|e| match e.sqlite_error_code() {
                Some(rusqlite::ErrorCode::ConstraintViolation) => {
                    Error::Conflict(trf!("you are already subscribed to {url}", url = url))
                }
                _ => e.into(),
            })?;
        self.feed(self.conn.last_insert_rowid())
    }

    pub fn update_feed(&self, id: i64, u: &FeedUpdate) -> Result<Feed> {
        self.feed(id)?;
        let tx = self.conn.unchecked_transaction()?;
        if let Some(t) = &u.title {
            tx.execute("UPDATE feeds SET custom_title = ?2 WHERE id = ?1", params![id, t.trim()])?;
        }
        if let Some(f) = &u.folder {
            tx.execute("UPDATE feeds SET folder = ?2 WHERE id = ?1", params![id, folder(Some(f))])?;
        }
        if let Some(m) = u.update_minutes {
            let m = (m > 0).then_some(m.clamp(5, 7 * 24 * 60));
            tx.execute("UPDATE feeds SET update_minutes = ?2 WHERE id = ?1", params![id, m])?;
        }
        if let Some(p) = u.paused {
            tx.execute("UPDATE feeds SET paused = ?2 WHERE id = ?1", params![id, p])?;
        }
        if let Some(url) = &u.url {
            tx.execute(
                "UPDATE feeds SET url = ?2, etag = NULL, last_modified = NULL WHERE id = ?1",
                params![id, url],
            )
            .map_err(|e| match e.sqlite_error_code() {
                Some(rusqlite::ErrorCode::ConstraintViolation) => {
                    Error::Conflict(trf!("you are already subscribed to {url}", url = url))
                }
                _ => e.into(),
            })?;
        }
        tx.commit()?;
        self.feed(id)
    }

    pub fn delete_feed(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM feeds WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// ETag and Last-Modified of the last download (to ask only for changes).
    pub fn feed_http_state(&self, id: i64) -> Result<(Option<String>, Option<String>)> {
        self.conn
            .query_row("SELECT etag, last_modified FROM feeds WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or(Error::NotFound)
    }

    /// Stores a download: feed data and new items. Returns how many items are new. Tombstones the
    /// feed no longer publishes are forgotten.
    pub fn save_feed_fetch(
        &self,
        id: i64,
        meta: &FeedMeta,
        items: &[NewFeedItem],
        now: DateTime<Utc>,
    ) -> Result<u32> {
        let tx = self.conn.unchecked_transaction()?;
        let n = tx.execute(
            "UPDATE feeds SET title = ?2, site_url = ?3, description = ?4, etag = ?5,
             last_modified = ?6, last_checked = ?7, last_error = NULL WHERE id = ?1",
            params![
                id,
                meta.title,
                meta.site_url,
                meta.description,
                meta.etag,
                meta.last_modified,
                ts(now)
            ],
        )?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        let mut new = 0;
        {
            let mut ins = tx.prepare_cached(
                "INSERT INTO feed_items (feed_id, guid, title, link, author, published, fetched_at, content)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (feed_id, guid) DO UPDATE SET
                    title = excluded.title, link = excluded.link, author = excluded.author,
                    published = COALESCE(excluded.published, published), content = excluded.content
                 WHERE NOT deleted AND (title IS NOT excluded.title OR content IS NOT excluded.content)",
            )?;
            let mut exists =
                tx.prepare_cached("SELECT 1 FROM feed_items WHERE feed_id = ?1 AND guid = ?2")?;
            // Newest in the feed first: that way arrival order follows the feed's order.
            for it in items.iter().rev() {
                let known = exists.exists(params![id, it.guid])?;
                ins.execute(params![
                    id,
                    it.guid,
                    it.title,
                    it.link,
                    it.author,
                    it.published.map(ts),
                    ts(now),
                    it.content
                ])?;
                if !known {
                    new += 1;
                }
            }
        }
        if !items.is_empty() {
            let guids: Vec<&str> = items.iter().map(|i| i.guid.as_str()).collect();
            let json = serde_json::to_string(&guids).map_err(|e| Error::Invalid(e.to_string()))?;
            tx.execute(
                "DELETE FROM feed_items WHERE feed_id = ?1 AND deleted
                 AND guid NOT IN (SELECT value FROM json_each(?2))",
                params![id, json],
            )?;
        }
        tx.commit()?;
        Ok(new)
    }

    /// Records a check without changes.
    pub fn touch_feed(&self, id: i64, now: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE feeds SET last_checked = ?2, last_error = NULL WHERE id = ?1",
            params![id, ts(now)],
        )?;
        Ok(())
    }

    /// Records a failure when checking the feed.
    pub fn set_feed_error(&self, id: i64, error: &str, now: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE feeds SET last_error = ?2, last_checked = ?3 WHERE id = ?1",
            params![id, error, ts(now)],
        )?;
        Ok(())
    }

    /// Items of a feed (or of all with `None`), newest first. `query` searches title, author and
    /// content.
    pub fn feed_items(
        &self,
        feed_id: Option<i64>,
        filter: FeedFilter,
        query: Option<&str>,
        limit: u32,
    ) -> Result<Vec<FeedItem>> {
        let cond = match filter {
            FeedFilter::All => "",
            FeedFilter::Unread => "AND NOT is_read",
            FeedFilter::Starred => "AND is_starred",
        };
        let q = query.map(str::trim).filter(|q| !q.is_empty()).map(|q| {
            format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"))
        });
        let mut st = self.conn.prepare(&format!(
            "{ITEM_SELECT} WHERE NOT deleted AND (?1 IS NULL OR feed_id = ?1) {cond}
             AND (?2 IS NULL OR title LIKE ?2 ESCAPE '\\' OR author LIKE ?2 ESCAPE '\\'
                  OR content LIKE ?2 ESCAPE '\\')
             ORDER BY COALESCE(published, fetched_at) DESC, id DESC LIMIT ?3"
        ))?;
        Ok(st
            .query_map(params![feed_id, q, limit], row_to_item)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn feed_item(&self, id: i64) -> Result<FeedItem> {
        self.conn
            .query_row(&format!("{ITEM_SELECT} WHERE id = ?1 AND NOT deleted"), [id], row_to_item)
            .optional()?
            .ok_or(Error::NotFound)
    }

    /// (Already sanitised) HTML of the item.
    pub fn feed_item_content(&self, id: i64) -> Result<String> {
        self.conn
            .query_row("SELECT content FROM feed_items WHERE id = ?1 AND NOT deleted", [id], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn set_feed_item_read(&self, id: i64, read: bool) -> Result<()> {
        self.item_update(id, "is_read", read)
    }

    pub fn set_feed_item_starred(&self, id: i64, starred: bool) -> Result<()> {
        self.item_update(id, "is_starred", starred)
    }

    fn item_update(&self, id: i64, col: &str, v: bool) -> Result<()> {
        match self.conn.execute(
            &format!("UPDATE feed_items SET {col} = ?2 WHERE id = ?1 AND NOT deleted"),
            params![id, v],
        )? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Marks a whole feed as read (or all of them with `None`). Returns how many.
    pub fn mark_feed_read(&self, feed_id: Option<i64>) -> Result<u32> {
        Ok(self.conn.execute(
            "UPDATE feed_items SET is_read = 1
             WHERE NOT is_read AND NOT deleted AND (?1 IS NULL OR feed_id = ?1)",
            [feed_id],
        )? as u32)
    }

    /// Deletes an item (the tombstone stays so it is not fetched again).
    pub fn delete_feed_item(&self, id: i64) -> Result<()> {
        match self.conn.execute(
            "UPDATE feed_items SET deleted = 1, content = '', is_starred = 0
             WHERE id = ?1 AND NOT deleted",
            [id],
        )? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Expires items older than `before` (never the starred ones; unread ones only if
    /// `include_unread`). Returns how many.
    pub fn expire_feed_items(&self, before: DateTime<Utc>, include_unread: bool) -> Result<u32> {
        Ok(self.conn.execute(
            "UPDATE feed_items SET deleted = 1, content = ''
             WHERE NOT deleted AND NOT is_starred AND (is_read OR ?2)
             AND COALESCE(published, fetched_at) < ?1",
            params![ts(before), include_unread],
        )? as u32)
    }

    /// Leaves at most `max` items per feed (not counting starred ones). Returns how many were
    /// removed.
    pub fn trim_feed_items(&self, max: u32) -> Result<u32> {
        Ok(self.conn.execute(
            "UPDATE feed_items SET deleted = 1, content = '' WHERE id IN (
                SELECT id FROM (
                    SELECT id, row_number() OVER (PARTITION BY feed_id
                        ORDER BY COALESCE(published, fetched_at) DESC, id DESC) AS n
                    FROM feed_items WHERE NOT deleted AND NOT is_starred
                ) WHERE n > ?1)",
            [max],
        )? as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn item(guid: &str, days_ago: i64) -> NewFeedItem {
        NewFeedItem {
            guid: guid.into(),
            title: format!("Título {guid}"),
            link: Some(format!("https://x.example/{guid}")),
            author: None,
            published: Some(Utc::now() - Duration::days(days_ago)),
            content: format!("<p>contenido {guid}</p>"),
        }
    }

    #[test]
    fn subscribe_fetch_read_and_expire() {
        let s = Store::open_in_memory().unwrap();
        let f = s.add_feed("https://x.example/rss", "", Some(" Tecnología ")).unwrap();
        assert_eq!(
            (f.title.as_str(), f.folder.as_deref()),
            ("https://x.example/rss", Some("Tecnología"))
        );
        assert!(matches!(s.add_feed("https://x.example/rss", "", None), Err(Error::Conflict(_))));

        let meta =
            FeedMeta { title: "Equis".into(), etag: Some("\"v1\"".into()), ..Default::default() };
        let now = Utc::now();
        let items = vec![item("a", 1), item("b", 40), item("c", 2)];
        assert_eq!(s.save_feed_fetch(f.id, &meta, &items, now).unwrap(), 3);
        assert_eq!(s.save_feed_fetch(f.id, &meta, &items, now).unwrap(), 0);
        let f = s.feed(f.id).unwrap();
        assert_eq!((f.title.as_str(), f.unread, f.total), ("Equis", 3, 3));
        assert_eq!(s.feed_http_state(f.id).unwrap().0.as_deref(), Some("\"v1\""));

        let list = s.feed_items(Some(f.id), FeedFilter::All, None, 100).unwrap();
        assert_eq!(
            list.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(),
            ["Título a", "Título c", "Título b"]
        );
        assert_eq!(s.feed_items(None, FeedFilter::All, Some("contenido c"), 10).unwrap().len(), 1);
        assert_eq!(s.feed_items(None, FeedFilter::All, Some("100%"), 10).unwrap().len(), 0);

        s.set_feed_item_read(list[0].id, true).unwrap();
        s.set_feed_item_starred(list[2].id, true).unwrap();
        assert_eq!(s.feed_items(None, FeedFilter::Unread, None, 10).unwrap().len(), 2);
        assert_eq!(s.feed_items(None, FeedFilter::Starred, None, 10).unwrap()[0].id, list[2].id);

        // Expiry: the old one is starred, so it is left alone.
        assert_eq!(s.expire_feed_items(now - Duration::days(30), true).unwrap(), 0);
        s.set_feed_item_starred(list[2].id, false).unwrap();
        assert_eq!(s.expire_feed_items(now - Duration::days(30), false).unwrap(), 0);
        assert_eq!(s.expire_feed_items(now - Duration::days(30), true).unwrap(), 1);
        // Still in the feed: it does not come back as new.
        assert_eq!(s.save_feed_fetch(f.id, &meta, &items, now).unwrap(), 0);
        assert_eq!(s.feed(f.id).unwrap().total, 2);
        // When the feed stops publishing it, the tombstone is forgotten.
        s.delete_feed_item(list[1].id).unwrap();
        assert!(s.feed_item(list[1].id).is_err());
        s.save_feed_fetch(f.id, &meta, &[item("a", 1), item("c", 2)], now).unwrap();
        let rows: i64 =
            s.conn.query_row("SELECT count(*) FROM feed_items", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 2);

        assert_eq!(s.mark_feed_read(None).unwrap(), 0);
        assert_eq!(s.trim_feed_items(1).unwrap(), 0);
        s.save_feed_fetch(f.id, &meta, &[item("d", 0)], now).unwrap();
        assert_eq!(s.mark_feed_read(Some(f.id)).unwrap(), 1);
        assert_eq!(s.trim_feed_items(1).unwrap(), 1);
        assert_eq!(s.feed(f.id).unwrap().total, 1);

        let u = s
            .update_feed(
                f.id,
                &FeedUpdate {
                    title: Some("Mío".into()),
                    folder: Some("".into()),
                    update_minutes: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!((u.title.as_str(), u.folder, u.update_minutes), ("Mío", None, Some(5)));
        s.set_feed_error(f.id, "404", now).unwrap();
        assert_eq!(s.feed(f.id).unwrap().last_error.as_deref(), Some("404"));
        s.delete_feed(f.id).unwrap();
        assert!(s.feeds().unwrap().is_empty());
    }
}
