// SPDX-License-Identifier: GPL-3.0-or-later
//! S3-compatible storage: private copies of the attachments, and files shared with a link.
//!
//! Under the configured folder of the bucket, attachments go in `attachments/` named after
//! their content (the same file is uploaded once) and shared files in `shared/<random>/<name>`.

use crate::storage_move::sha256;
use crate::{Error, Result, Service};
use chrono::{DateTime, Duration, Utc};
use rustlook_core::config::{LinkKind, StorageConfig};
use rustlook_core::{Attachment, AttachmentData, OutgoingMessage, SharedFile};
use rustlook_crypto::sealed::SealKey;
use rustlook_i18n::tr;
use rustlook_s3::{Client, Meta, Options};
use rustlook_secrets::SecretKind;
use std::collections::HashSet;
use std::path::Path;

/// What [`Service::sync_storage`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct StorageReport {
    /// Attachments uploaded.
    pub uploaded: usize,
    /// Objects deleted from the bucket.
    pub deleted: usize,
    /// Objects that were in the bucket without encryption and now are encrypted.
    pub encrypted: usize,
}

/// Ending of the encrypted objects.
const ENCRYPTED: &str = ".enc";

pub(crate) fn is_encrypted(key: &str) -> bool {
    key.ends_with(ENCRYPTED)
}

/// Last part of the path in the bucket, which does not change when moving it to another one.
fn last_part(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

pub(crate) fn not_configured() -> Error {
    Error::Action(tr("the storage is not set up (Preferences → Storage)").into())
}

impl Service {
    /// Client for the settings `c`. `secret`: the one typed, or `None` for the stored one.
    pub(crate) async fn storage_client(
        &self,
        c: &StorageConfig,
        secret: Option<&str>,
    ) -> Result<Client> {
        if c.endpoint.is_empty() || c.bucket.is_empty() || c.access_key.is_empty() {
            return Err(not_configured());
        }
        let secret_key = match secret {
            Some(s) => s.to_string(),
            None => self.secrets.get(&SecretKind::StorageKey).await?.ok_or_else(not_configured)?,
        };
        Ok(Client::new(Options {
            endpoint: c.endpoint.clone(),
            region: c.region.clone(),
            bucket: c.bucket.clone(),
            path_style: c.path_style,
            access_key: c.access_key.clone(),
            secret_key,
            insecure_tls: self.insecure_tls,
        })?)
    }

    /// Settings and client, if the storage is enabled.
    async fn enabled_storage(&self) -> Result<(StorageConfig, Client)> {
        let c = self.settings().storage;
        if !c.enabled {
            return Err(not_configured());
        }
        let client = self.storage_client(&c, None).await?;
        Ok((c, client))
    }

    pub async fn has_storage_secret(&self) -> Result<bool> {
        Ok(self.secrets.get(&SecretKind::StorageKey).await?.is_some())
    }

    /// Stores the secret key in the keyring.
    pub async fn set_storage_secret(&self, secret: &str) -> Result<()> {
        let label = tr("Rustlook: storage secret key");
        Ok(self.secrets.set(&SecretKind::StorageKey, label, secret).await?)
    }

    /// Checks some settings before saving them: uploads, reads and deletes a small file.
    pub async fn test_storage(&self, c: &StorageConfig, secret: Option<&str>) -> Result<()> {
        let c = rustlook_core::config::Config { storage: c.clone(), ..Default::default() };
        let c = c.clamped().storage;
        let client = self.storage_client(&c, secret).await?;
        Ok(client.test(&c.key_prefix()).await?)
    }

    // ---- Attachments ----

    /// Uploads the attachments that are missing from the bucket and deletes from it what is no
    /// longer needed.
    pub async fn sync_storage(&self) -> Result<StorageReport> {
        let _guard = self.storage_sync.lock().await;
        let (c, client) = self.enabled_storage().await?;
        let mut report = StorageReport::default();
        if c.store_attachments {
            let min = i64::from(c.min_attachment_kb) * 1024;
            // Objects known to be in the bucket.
            let mut there = HashSet::new();
            let pending = self.store().attachments_to_upload(min)?;
            for id in pending {
                // It may have been deleted in the meantime.
                let (a, data) = match self.store().attachment_data(id) {
                    Ok((a, Some(data))) => (a, data),
                    Ok(_) | Err(rustlook_store::Error::NotFound) => continue,
                    Err(e) => return Err(e.into()),
                };
                let name = self.object_name(&data, c.encrypt_attachments)?;
                let key = format!("{}attachments/{name}", c.key_prefix());
                if !client.exists(&key).await? {
                    self.put_attachment(&client, &key, data, &a.content_type).await?;
                }
                match self.store().set_attachment_remote_key(id, &key) {
                    Ok(()) => report.uploaded += 1,
                    Err(rustlook_store::Error::NotFound) => {}
                    Err(e) => return Err(e.into()),
                }
                there.insert(key);
            }
            if c.encrypt_attachments {
                report.encrypted = self.encrypt_uploaded(&c, &client).await?;
            }
            if !c.keep_local {
                let messages = self.store().messages_with_local_copies()?;
                for id in messages {
                    self.ensure_uploaded(id, &client, &mut there).await?;
                    let mut store = self.store();
                    let raw = store.message_raw(id)?;
                    let signed = raw.is_some_and(|r| rustlook_mail::secure::detect(&r).is_some());
                    store.drop_local_copies(id, signed)?;
                }
            }
        }
        let trash = self.store().remote_trash()?;
        for key in trash {
            client.delete(&key).await?;
            self.store().forget_remote_trash(&key)?;
            report.deleted += 1;
        }
        if c.delete_shared_days > 0 {
            let now = Utc::now();
            let limit = now - Duration::days(i64::from(c.delete_shared_days));
            let files = self.store().shared_files()?;
            // Never before its link expires.
            let old = |f: &SharedFile| f.created_at < limit && f.expires_at.is_none_or(|e| e < now);
            for f in files.iter().filter(|f| old(f)) {
                client.delete(&f.key).await?;
                self.store().delete_shared_file(f.id)?;
                report.deleted += 1;
            }
        }
        Ok(report)
    }

    fn seal_key(&self) -> Result<SealKey> {
        let secret = self.store().storage_key(&rustlook_secrets::generate_key()?)?;
        Ok(SealKey::new(secret.as_bytes())?)
    }

    /// Name in the bucket for an attachment.
    pub(crate) fn object_name(&self, data: &[u8], encrypted: bool) -> Result<String> {
        match encrypted {
            true => Ok(format!("{}{ENCRYPTED}", self.seal_key()?.name(data)?)),
            false => Ok(sha256(data)),
        }
    }

    /// Uploads an attachment, encrypted if its key says so.
    pub(crate) async fn put_attachment(
        &self,
        client: &Client,
        key: &str,
        data: Vec<u8>,
        content_type: &str,
    ) -> Result<()> {
        let (data, content_type) = match is_encrypted(key) {
            true => (self.seal_key()?.seal(last_part(key), &data)?, "application/octet-stream"),
            false => (data, content_type),
        };
        Ok(client.put(key, data, &Meta { content_type, download_as: None }).await?)
    }

    /// Downloads an attachment and decrypts it if needed.
    async fn get_attachment(&self, client: &Client, key: &str, size: i64) -> Result<Vec<u8>> {
        let data = client.get(key, size as u64).await?;
        match is_encrypted(key) {
            true => Ok(self.seal_key()?.open(last_part(key), &data)?),
            false => Ok(data),
        }
    }

    /// Replaces what was uploaded without encryption by an encrypted copy. Returns how many.
    async fn encrypt_uploaded(&self, c: &StorageConfig, client: &Client) -> Result<usize> {
        let mut plain = self.store().remote_attachments()?;
        plain.retain(|(key, _)| !is_encrypted(key));
        let mut done = 0;
        for (old, id) in plain {
            let (a, local) = match self.store().attachment_data(id) {
                Ok(found) => found,
                Err(rustlook_store::Error::NotFound) => continue,
                Err(e) => return Err(e.into()),
            };
            let data = match local {
                Some(data) => data,
                None => match self.get_attachment(client, &old, a.size).await {
                    Ok(data) => data,
                    Err(Error::Storage(rustlook_s3::Error::NotFound)) => continue,
                    Err(e) => return Err(e),
                },
            };
            // The old one is about to be deleted: it must be the right content.
            if last_part(&old) != sha256(&data) {
                tracing::warn!(key = old, "the object is not what was uploaded: left as it is");
                continue;
            }
            let new = format!("{}attachments/{}", c.key_prefix(), self.object_name(&data, true)?);
            if !client.exists(&new).await? {
                self.put_attachment(client, &new, data, &a.content_type).await?;
            }
            self.store().replace_remote_key(&old, &new)?;
            done += 1;
        }
        Ok(done)
    }

    /// Uploads again the attachments of a message that are not in the bucket: it may have been
    /// changed for another one without copying them. Without this, removing the local copy would
    /// lose them.
    async fn ensure_uploaded(
        &self,
        message_id: i64,
        client: &Client,
        there: &mut HashSet<String>,
    ) -> Result<()> {
        let copies = self.store().local_copies(message_id)?;
        for (id, key) in copies {
            if there.contains(&key) {
                continue;
            }
            if !client.exists(&key).await? {
                let (a, data) = match self.store().attachment_data(id) {
                    Ok((a, Some(data))) => (a, data),
                    Ok(_) | Err(rustlook_store::Error::NotFound) => continue,
                    Err(e) => return Err(e.into()),
                };
                self.put_attachment(client, &key, data, &a.content_type).await?;
            }
            there.insert(key);
        }
        Ok(())
    }

    /// An attachment with its content: from this computer, the storage or, if it is not there
    /// any more, the mail server.
    pub async fn attachment_content(&self, id: i64) -> Result<(Attachment, Vec<u8>)> {
        let (a, key) = {
            let store = self.store();
            match store.attachment_data(id)? {
                (a, Some(data)) => return Ok((a, data)),
                (a, None) => (a, store.attachment_remote_key(id)?),
            }
        };
        let stored = async {
            // Even if the storage is now disabled: what was uploaded is still there.
            let client = self.storage_client(&self.settings().storage, None).await?;
            self.get_attachment(&client, &key.ok_or_else(not_configured)?, a.size).await
        }
        .await;
        let error = match stored {
            Ok(data) => return Ok((a, data)),
            Err(e) => e,
        };
        tracing::warn!(error = %error, "attachment not in the storage: asking the mail server");
        match self.attachment_from_server(&a).await {
            Ok(Some(data)) => Ok((a, data)),
            Ok(None) => Err(error),
            Err(e) => {
                tracing::warn!(error = %e, "attachment not on the mail server either");
                Err(error)
            }
        }
    }

    pub(crate) async fn attachment_from_server(&self, a: &Attachment) -> Result<Option<Vec<u8>>> {
        let (account, path, uid) = {
            let store = self.store();
            let m = store.message(a.message_id)?;
            let f = store.folder(m.folder_id)?;
            (store.account(f.account_id)?, f.path, m.uid)
        };
        let mut client = self.imap_connect(&account).await?;
        client.select(&path).await?;
        let messages = client.fetch_messages(&[uid]).await?;
        let _ = client.logout().await;
        let same = |x: &AttachmentData| x.filename == a.filename && x.data.len() as i64 == a.size;
        Ok(messages
            .into_iter()
            .flat_map(|m| m.attachments)
            .find(|x| x.content_id.is_none() && same(x))
            .map(|x| x.data))
    }

    // ---- Shared files ----

    /// Uploads a file from disk and creates its link.
    pub async fn share_file(&self, path: &Path, content_type: &str) -> Result<SharedFile> {
        let _same_bucket = self.storage_bucket.read().await;
        let (c, client) = self.enabled_storage().await?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (key, name) = shared_key(&c, &name)?;
        let meta = Meta { content_type, download_as: Some(&name) };
        let size = client.put_file(&key, path, &meta).await?;
        self.record_shared(&c, &client, &key, &name, size as i64)
    }

    /// Uploads some content and creates its link.
    pub async fn share_data(&self, a: AttachmentData) -> Result<SharedFile> {
        let _same_bucket = self.storage_bucket.read().await;
        let (c, client) = self.enabled_storage().await?;
        let (key, name) = shared_key(&c, a.filename.as_deref().unwrap_or_default())?;
        let size = a.data.len() as i64;
        let meta = Meta { content_type: &a.content_type, download_as: Some(&name) };
        client.put(&key, a.data, &meta).await?;
        self.record_shared(&c, &client, &key, &name, size)
    }

    fn record_shared(
        &self,
        c: &StorageConfig,
        client: &Client,
        key: &str,
        name: &str,
        size: i64,
    ) -> Result<SharedFile> {
        let (url, expires) = make_link(c, client, key);
        Ok(self.store().add_shared_file(key, name, size, &url, Utc::now(), expires)?)
    }

    /// Creates a new link for a file already shared.
    pub async fn renew_link(&self, id: i64) -> Result<SharedFile> {
        let _same_bucket = self.storage_bucket.read().await;
        let file = self.store().shared_file(id)?;
        let (c, client) = self.enabled_storage().await?;
        let (url, expires) = make_link(&c, &client, &file.key);
        Ok(self.store().set_shared_link(id, &url, expires)?)
    }

    /// Deletes the file from the bucket: all its links stop working.
    pub async fn delete_shared_file(&self, id: i64) -> Result<()> {
        let _same_bucket = self.storage_bucket.read().await;
        let file = self.store().shared_file(id)?;
        let (_, client) = self.enabled_storage().await?;
        client.delete(&file.key).await?;
        Ok(self.store().delete_shared_file(id)?)
    }

    /// Signs again the links of the message (not those in quoted text), so that their days count
    /// from now: it may be an old draft or a scheduled message.
    pub(crate) async fn refresh_links(&self, out: &OutgoingMessage) -> Result<OutgoingMessage> {
        let mut out = out.clone();
        let files = self.store().shared_files()?;
        let used: Vec<_> = files
            .into_iter()
            .filter_map(|f| Some((f.url.split_once('?')?.0.to_string(), f)))
            .filter(|(base, _)| {
                let html = out.body_html.as_deref().unwrap_or_default();
                out.body_text.contains(base.as_str()) || html.contains(base.as_str())
            })
            .collect();
        if used.is_empty() {
            return Ok(out);
        }
        // Without storage the links are sent as they are.
        let Ok((c, client)) = self.enabled_storage().await else { return Ok(out) };
        for (base, f) in used {
            // Another bucket, or links that no longer carry a signature.
            if c.link != LinkKind::Signed || client.plain_url(&f.key) != base {
                continue;
            }
            let (url, expires) = make_link(&c, &client, &f.key);
            let text = replace_link(&out.body_text, &base, &url);
            let html = out.body_html.as_deref().and_then(|h| replace_html_link(h, &base, &url));
            if text.is_some() || html.is_some() {
                out.body_text = text.unwrap_or(out.body_text);
                out.body_html = html.or(out.body_html);
                self.store().set_shared_link(f.id, &url, expires)?;
            }
        }
        Ok(out)
    }
}

/// Path in the bucket and name for a file to be shared. The random part makes the address
/// impossible to guess.
fn shared_key(c: &StorageConfig, name: &str) -> Result<(String, String)> {
    let name: String = name
        .chars()
        .map(|ch| if ch.is_control() || "/\\".contains(ch) { '_' } else { ch })
        .collect();
    let name = match name.trim() {
        "" | "." | ".." => tr("file").to_string(),
        n => n.to_string(),
    };
    let random = rustlook_secrets::generate_key()?;
    Ok((format!("{}shared/{}/{name}", c.key_prefix(), &random[..32]), name))
}

pub(crate) fn make_link(
    c: &StorageConfig,
    client: &Client,
    key: &str,
) -> (String, Option<DateTime<Utc>>) {
    match c.link {
        LinkKind::Signed => {
            let days = i64::from(c.link_days);
            let url = client.presigned(key, days as u64 * 24 * 60 * 60);
            (url, Some(Utc::now() + Duration::days(days)))
        }
        LinkKind::Public if c.public_url.is_empty() => (client.plain_url(key), None),
        LinkKind::Public => {
            let base = c.public_url.trim_end_matches('/');
            (format!("{base}/{}", rustlook_s3::encode(key, true)), None)
        }
    }
}

/// Replaces `base?signature` with `url` outside quoted lines. `None` if there was none.
fn replace_link(text: &str, base: &str, url: &str) -> Option<String> {
    let start = format!("{base}?");
    let mut found = false;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if line.starts_with('>') {
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while let Some(i) = rest.find(&start) {
            found = true;
            out.push_str(&rest[..i]);
            out.push_str(url);
            let after = &rest[i + start.len()..];
            let end = after
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || "-._~%&=".contains(ch)))
                .unwrap_or(after.len());
            rest = &after[end..];
        }
        out.push_str(rest);
    }
    found.then_some(out)
}

/// Like [`replace_link`], in HTML: skips what is inside `<blockquote>`.
fn replace_html_link(html: &str, base: &str, url: &str) -> Option<String> {
    let start = format!("{base}?");
    let url = url.replace('&', "&amp;");
    let (mut found, mut depth) = (false, 0usize);
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    loop {
        let marks = [start.as_str(), "<blockquote", "</blockquote"];
        let next = marks.iter().filter_map(|m| Some((rest.find(m)?, *m))).min();
        let Some((i, mark)) = next else { break };
        out.push_str(&rest[..i]);
        rest = &rest[i + mark.len()..];
        match mark {
            "<blockquote" => depth += 1,
            "</blockquote" => depth = depth.saturating_sub(1),
            _ if depth == 0 => {
                found = true;
                out.push_str(&url);
                rest = &rest[query_len(rest)..];
                continue;
            }
            _ => {}
        }
        out.push_str(mark);
    }
    out.push_str(rest);
    found.then_some(out)
}

/// How much of `s`, which is HTML, is still the query of an address.
fn query_len(s: &str) -> usize {
    let mut len = 0;
    while let Some(c) = s[len..].chars().next() {
        len += match c {
            '&' if s[len..].starts_with("&amp;") => "&amp;".len(),
            c if c.is_ascii_alphanumeric() || "-._~%=".contains(c) => 1,
            _ => break,
        };
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_links_except_quoted() {
        let text = "Hola https://s/b/f.pdf?X=1&S=ab%2F, mira\n> https://s/b/f.pdf?X=1\nhttps://s/b/f.pdf?X=2";
        assert_eq!(
            replace_link(text, "https://s/b/f.pdf", "NEW").unwrap(),
            "Hola NEW, mira\n> https://s/b/f.pdf?X=1\nNEW"
        );
        assert_eq!(replace_link("> https://s/b/f.pdf?X=1", "https://s/b/f.pdf", "NEW"), None);
    }

    #[test]
    fn replaces_links_in_html_except_quoted() {
        let html = "<a href=\"https://s/f?X=1&amp;S=a%2F\">https://s/f?X=1&amp;S=a%2F</a>&nbsp;\
                    <blockquote>https://s/f?X=1</blockquote>https://s/f?X=2&lt;";
        assert_eq!(
            replace_html_link(html, "https://s/f", "NEW?a=1&b=2").unwrap(),
            "<a href=\"NEW?a=1&amp;b=2\">NEW?a=1&amp;b=2</a>&nbsp;\
             <blockquote>https://s/f?X=1</blockquote>NEW?a=1&amp;b=2&lt;"
        );
        assert_eq!(replace_html_link("<p>nada</p>", "https://s/f", "NEW"), None);
    }

    #[test]
    fn shared_names() {
        let c = StorageConfig::default();
        let (key, name) = shared_key(&c, "../a/b.pdf").unwrap();
        assert_eq!(name, ".._a_b.pdf");
        assert!(key.starts_with("rustlook/shared/") && key.ends_with("/.._a_b.pdf"), "{key}");
        assert_ne!(shared_key(&c, "x").unwrap().0, shared_key(&c, "x").unwrap().0);
    }

    #[test]
    fn public_links() {
        let client = Client::new(Options {
            endpoint: "s3.example.com".into(),
            bucket: "b".into(),
            path_style: true,
            ..Default::default()
        })
        .unwrap();
        let mut c = StorageConfig { link: LinkKind::Public, ..Default::default() };
        assert_eq!(make_link(&c, &client, "a b"), ("https://s3.example.com/b/a%20b".into(), None));
        c.public_url = "https://files.example.com/".into();
        assert_eq!(make_link(&c, &client, "a b").0, "https://files.example.com/a%20b");
    }
}
