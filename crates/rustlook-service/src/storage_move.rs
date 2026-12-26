// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving what is in the S3 storage: back to this computer, or to another bucket.

use crate::storage::{is_encrypted, make_link};
use crate::{Error, Result, Service};
use rustlook_core::config::{Config, StorageConfig};
use rustlook_i18n::tr;
use rustlook_s3::Client;
use rustlook_secrets::SecretKind;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

/// Called with how many are done and how many there are.
pub type Progress<'a> = &'a (dyn Fn(usize, usize) + Send + Sync);

/// What [`Service::restore_attachments`] or [`Service::move_storage`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct MoveReport {
    /// Files that are now in their new place.
    pub moved: usize,
    /// Files that were neither in the bucket nor on the mail server.
    pub missing: usize,
}

/// An object of the bucket.
enum Object {
    /// With one of the attachments that use it.
    Attachment(i64),
    /// With its size.
    Shared(i64),
}

impl Service {
    /// Brings back to this computer the attachments that are only in the bucket, and from now on
    /// keeps a local copy. Nothing is deleted from the bucket. If it is interrupted, what was
    /// brought stays, and calling it again goes on.
    pub async fn restore_attachments(&self, progress: Progress<'_>) -> Result<MoveReport> {
        let _guard = self.storage_sync.lock().await;
        // Otherwise the next sync would remove them again.
        if !self.settings().storage.keep_local {
            self.change_settings(|c| {
                let storage = StorageConfig { keep_local: true, ..c.storage.clone() };
                Ok(Config { storage, ..c.clone() })
            })?;
        }
        let ids = self.store().attachments_only_remote()?;
        let mut report = MoveReport::default();
        for (i, id) in ids.iter().enumerate() {
            progress(i, ids.len());
            let data = match self.attachment_content(*id).await {
                Ok((_, data)) => data,
                // The message was deleted in the meantime.
                Err(Error::Store(rustlook_store::Error::NotFound)) => continue,
                Err(Error::Storage(rustlook_s3::Error::NotFound) | Error::Crypto(_)) => {
                    report.missing += 1;
                    continue;
                }
                Err(e) => return Err(e),
            };
            match self.store().restore_local_copy(*id, &data) {
                Ok(()) => report.moved += 1,
                Err(rustlook_store::Error::NotFound) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(report)
    }

    /// Copies everything uploaded to the bucket of `target` and then changes to it. `secret`: the
    /// secret key of the new one, or `None` if it is the same.
    ///
    /// The settings only change once everything is copied; if something fails before, the old
    /// bucket stays in use and calling it again goes on. Nothing is deleted from the old bucket:
    /// the links already sent still point to it.
    pub async fn move_storage(
        &self,
        target: &StorageConfig,
        secret: Option<&str>,
        progress: Progress<'_>,
    ) -> Result<MoveReport> {
        let _guard = self.storage_sync.lock().await;
        let from_config = self.settings().storage;
        let target = Config { storage: from_config.with_bucket_of(target), ..Default::default() };
        let target = target.clamped().storage;
        if from_config.same_bucket(&target) {
            return Err(Error::Action(tr("it is the bucket already in use").into()));
        }
        let from = self.storage_client(&from_config, None).await?;
        let to = self.storage_client(&target, secret).await?;
        to.test(&target.key_prefix()).await?;

        let prefix = target.key_prefix();
        let mut report = MoveReport::default();
        let mut done = HashSet::new();
        self.copy_objects(&from, &to, &prefix, &mut done, &mut report, progress).await?;
        // What was shared in the meantime. From here until the change, nobody shares.
        let _alone = self.storage_bucket.write().await;
        self.copy_objects(&from, &to, &prefix, &mut done, &mut report, progress).await?;

        let old_secret = self.secrets.get(&SecretKind::StorageKey).await?;
        if let Some(s) = secret {
            self.set_storage_secret(s).await?;
        }
        let changed = self.change_settings(|c| {
            Ok(Config { storage: c.storage.with_bucket_of(&target), ..c.clone() })
        });
        if let Err(e) = changed {
            if let Some(s) = old_secret.filter(|_| secret.is_some()) {
                self.set_storage_secret(&s).await?;
            }
            return Err(e);
        }
        let mut store = self.store();
        store.rename_remote_keys(|key| moved_key(key, &prefix))?;
        let files = store.shared_files()?;
        for f in &files {
            let (url, expires) = make_link(&target, &to, &f.key);
            store.set_shared_link(f.id, &url, expires)?;
        }
        // Copied, but deleted here before finishing.
        let mut used: HashSet<String> = files.into_iter().map(|f| f.key).collect();
        used.extend(store.remote_attachments()?.into_iter().map(|(key, _)| key));
        for key in done.iter().map(|key| moved_key(key, &prefix)).filter(|k| !used.contains(k)) {
            store.add_remote_trash(&key)?;
        }
        Ok(report)
    }

    /// Copies the objects that are not in `done`, and adds them to it.
    async fn copy_objects(
        &self,
        from: &Client,
        to: &Client,
        prefix: &str,
        done: &mut HashSet<String>,
        report: &mut MoveReport,
        progress: Progress<'_>,
    ) -> Result<()> {
        let mut objects: Vec<(String, Object)> = {
            let store = self.store();
            let attachments = store.remote_attachments()?;
            let shared = store.shared_files()?;
            let attachments = attachments.into_iter().map(|(k, id)| (k, Object::Attachment(id)));
            attachments.chain(shared.into_iter().map(|f| (f.key, Object::Shared(f.size)))).collect()
        };
        objects.retain(|(key, _)| !done.contains(key));
        let total = done.len() + objects.len();
        for (key, object) in objects {
            progress(done.len(), total);
            let new = moved_key(&key, prefix);
            let copied = to.exists(&new).await?
                || match object {
                    Object::Attachment(id) => {
                        self.copy_attachment(id, &key, from, to, &new).await?
                    }
                    Object::Shared(size) => copy(from, &key, size, to, &new).await?,
                };
            match copied {
                true => report.moved += 1,
                false => report.missing += 1,
            }
            done.insert(key);
        }
        Ok(())
    }

    /// Copies an attachment from this computer, the old bucket or the mail server. `false` if it
    /// is nowhere.
    async fn copy_attachment(
        &self,
        id: i64,
        key: &str,
        from: &Client,
        to: &Client,
        new_key: &str,
    ) -> Result<bool> {
        let found = self.store().attachment_data(id);
        let (a, local) = match found {
            Ok(found) => found,
            // Deleted in the meantime, but another message may use the same object.
            Err(rustlook_store::Error::NotFound) => return copy(from, key, 0, to, new_key).await,
            Err(e) => return Err(e.into()),
        };
        let encrypted = is_encrypted(key);
        let data = match local {
            Some(data) => data,
            None if copy(from, key, a.size, to, new_key).await? => return Ok(true),
            None => match self.attachment_from_server(&a).await {
                Ok(Some(data)) if key.ends_with(&self.object_name(&data, encrypted)?) => data,
                Ok(_) => return Ok(false),
                Err(e) => {
                    tracing::warn!(error = %e, "attachment not on the mail server either");
                    return Ok(false);
                }
            },
        };
        self.put_attachment(to, new_key, data, &a.content_type).await?;
        Ok(true)
    }
}

/// `false` if the object is not in `from`.
async fn copy(from: &Client, key: &str, size: i64, to: &Client, new_key: &str) -> Result<bool> {
    match from.copy_to(key, size as u64, to, new_key).await {
        Ok(()) => Ok(true),
        Err(rustlook_s3::Error::NotFound) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Key of an object in a bucket whose folder is `prefix`: `attachments/<hash>` and
/// `shared/<random>/<name>` stay the same, whatever comes before.
fn moved_key(key: &str, prefix: &str) -> String {
    let parts: Vec<&str> = key.split('/').collect();
    let own = match parts.as_slice() {
        [.., "attachments", _] => 2,
        [.., "shared", _, _] => 3,
        _ => return key.to_string(),
    };
    format!("{prefix}{}", parts[parts.len() - own..].join("/"))
}

pub(crate) fn sha256(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_in_another_folder() {
        assert_eq!(moved_key("rustlook/attachments/ab", "a/b/"), "a/b/attachments/ab");
        assert_eq!(moved_key("attachments/ab", "x/"), "x/attachments/ab");
        assert_eq!(moved_key("shared/shared/r/attachments", ""), "shared/r/attachments");
        assert_eq!(moved_key("other", "x/"), "other");
        let once = moved_key("a/shared/r/n.pdf", "b/");
        assert_eq!(moved_key(&once, "b/"), once);
    }
}
