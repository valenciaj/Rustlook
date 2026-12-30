// SPDX-License-Identifier: GPL-3.0-or-later
//! Backups of everything Rustlook keeps (mail, calendars, contacts, settings and passwords) in a
//! file encrypted with a password, and restoring them.
//!
//! Restoring has two steps. [`prepare_restore`] checks the backup and leaves its database next to
//! the one in use; [`apply_restore`] swaps them the next time Rustlook starts, before anything
//! opens it. The replaced data is kept, in the same format, to undo it.

use crate::{DB_FILE, Error, Result, Service, config, create_private_dir};
use chrono::{DateTime, NaiveDateTime, Utc};
use rustlook_core::AuthMethod;
use rustlook_core::config::Config;
use rustlook_i18n::{tr, trf};
use rustlook_secrets::{SecretKind, SecretStore};
pub use rustlook_store::BackupSummary;
use rustlook_store::{BackupExtras, BackupSecret, Store};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Extension of the backups, without the dot.
pub const EXTENSION: &str = "rustlook-backup";
pub const MIN_PASSWORD: usize = 8;

/// Restored database, waiting for the next start.
const PENDING_FILE: &str = "rustlook-restore.db";
/// Database that the last restore replaced.
const PREVIOUS_FILE: &str = "rustlook-previous.db";
/// Backup being made, or being unpacked.
const TEMP_FILE: &str = "rustlook-backup.tmp";
const DATE_FORMAT: &str = "%Y-%m-%dT%H%M%SZ";

/// An automatic backup of this computer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BackupFile {
    pub path: PathBuf,
    pub created_at: DateTime<Utc>,
    pub size: u64,
}

fn failed(m: impl Into<String>) -> Error {
    Error::Action(m.into())
}

fn wrong_password(e: rustlook_store::Error) -> Error {
    match e {
        rustlook_store::Error::BadKey => {
            failed(tr("the password is wrong or the file is not a Rustlook backup"))
        }
        rustlook_store::Error::Invalid(m) => failed(m),
        e => failed(trf!("could not read the backup: {e}", e = e)),
    }
}

fn check_password(password: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(failed(trf!("the password needs at least {n} characters", n = MIN_PASSWORD)));
    }
    Ok(())
}

/// Runs on another thread something that keeps the disk busy for a while.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    match tokio::task::spawn_blocking(f).await {
        Ok(r) => r,
        Err(e) => Err(failed(e.to_string())),
    }
}

/// The files SQLite may leave next to a database.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut p = OsString::from(path);
    p.push(suffix);
    p.into()
}

fn remove_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn remove_database(path: &Path) -> std::io::Result<()> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        remove_if_exists(&with_suffix(path, suffix))?;
    }
    Ok(())
}

/// Renames a closed database, replacing `to`. What had not reached the main file goes along.
fn rename_database(from: &Path, to: &Path) -> std::io::Result<()> {
    remove_database(to)?;
    let wal = with_suffix(from, "-wal");
    if wal.exists() {
        std::fs::rename(&wal, with_suffix(to, "-wal"))?;
    }
    remove_if_exists(&with_suffix(from, "-shm"))?;
    std::fs::rename(from, to)
}

/// Moves a finished backup to its place, which may be on another disk. A file already there is
/// only replaced once the new one is complete.
fn put_in_place(temp: &Path, target: &Path) -> std::io::Result<()> {
    if std::fs::rename(temp, target).is_ok() {
        return Ok(());
    }
    let part = with_suffix(target, ".part");
    let copied: std::io::Result<()> = (|| {
        std::fs::copy(temp, &part)?;
        std::fs::OpenOptions::new().write(true).open(&part)?.sync_all()?;
        std::fs::rename(&part, target)
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    let _ = std::fs::remove_file(temp);
    copied
}

#[cfg(unix)]
fn only_for_the_user(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn only_for_the_user(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// The secrets that go with a database, with the name they have in the keyring.
fn secrets_of(store: &Store) -> Result<Vec<(SecretKind, String)>> {
    let mut all = Vec::new();
    for a in store.accounts()? {
        let kind = match a.auth {
            AuthMethod::Password => SecretKind::AccountPassword { account_id: a.id },
            AuthMethod::OAuth { .. } => SecretKind::OAuthTokens { account_id: a.id },
        };
        all.push((kind, format!("Rustlook: {}", a.email)));
    }
    for a in store.dav_accounts()?.into_iter().filter(|a| a.mail_account_id.is_none()) {
        let kind = SecretKind::DavPassword { dav_account_id: a.id };
        all.push((kind, format!("Rustlook: {} ({})", a.name, a.username)));
    }
    for k in store.crypto_keys()?.into_iter().filter(|k| k.has_secret) {
        all.push((
            SecretKind::CryptoSecret { key_id: k.id },
            trf!("Rustlook: key for {}", k.label),
        ));
    }
    all.push((SecretKind::StorageKey, tr("Rustlook: storage secret key").into()));
    all.push((SecretKind::JevKey, tr("Rustlook: TypeSafe API key").into()));
    all.push((SecretKind::OpenAiKey, tr("Rustlook: OpenAI API key").into()));
    all.push((SecretKind::BackupPassword, tr("Rustlook: password of the backups").into()));
    Ok(all)
}

async fn extras(
    kinds: Vec<(SecretKind, String)>,
    secrets: &dyn SecretStore,
    config: &Config,
) -> Result<BackupExtras> {
    let mut found = Vec::new();
    for (kind, label) in kinds {
        let Some(value) = secrets.get(&kind).await? else { continue };
        let (name, id) = kind.parts();
        found.push(BackupSecret { kind: name.into(), id, label, value });
    }
    Ok(BackupExtras {
        created_at: Utc::now(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        config: config::to_text(config).map_err(failed)?,
        secrets: found,
    })
}

impl Service {
    /// Makes a backup in `target`, replacing it if it exists.
    pub async fn back_up(&self, target: &Path, password: &str) -> Result<()> {
        check_password(password)?;
        let _one = self.backup.lock().await;
        self.make_backup(target, password).await
    }

    async fn make_backup(&self, target: &Path, password: &str) -> Result<()> {
        let kinds = secrets_of(&self.store())?;
        let extras = extras(kinds, self.secrets.as_ref(), &self.saved_settings()).await?;
        let (target, password) = (target.to_path_buf(), password.to_string());
        let db = self.store().file();
        let source = match db {
            Some(db) => {
                let key = self.secrets.get(&SecretKind::DatabaseKey).await?;
                Some((db.clone(), key.ok_or(Error::MissingDatabaseKey(db))?))
            }
            None => None,
        };
        let store = self.store.clone();
        blocking(move || {
            // First next to the database: SQLite does not work well on every network drive.
            let temp = match &source {
                Some((db, _)) => db.with_file_name(TEMP_FILE),
                None => with_suffix(&target, ".part"),
            };
            remove_database(&temp)?;
            let made = match &source {
                Some((db, key)) => rustlook_store::back_up_file(db, key, &temp, &password, &extras),
                None => store
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .back_up(&temp, &password, &extras),
            };
            let done = made.map_err(Error::from).and_then(|()| {
                only_for_the_user(&temp)?;
                put_in_place(&temp, &target)
                    .map_err(|e| failed(trf!("could not write {0}: {1}", target.display(), e)))
            });
            if done.is_err() {
                let _ = remove_database(&temp);
            }
            done
        })
        .await
    }

    /// Stores in the keyring the password of the automatic backups.
    pub async fn set_backup_password(&self, password: &str) -> Result<()> {
        check_password(password)?;
        let label = tr("Rustlook: password of the backups");
        Ok(self.secrets.set(&SecretKind::BackupPassword, label, password).await?)
    }

    pub async fn has_backup_password(&self) -> Result<bool> {
        Ok(self.secrets.get(&SecretKind::BackupPassword).await?.is_some())
    }

    /// Start of the name of the automatic backups. It is different on each computer, so that
    /// several can share a folder without deleting each other's.
    async fn backup_prefix(&self) -> Result<String> {
        let key = self.secrets.get(&SecretKind::DatabaseKey).await?.unwrap_or_default();
        let hash = Sha256::digest(format!("rustlook backup name {key}"));
        let id: String = hash.iter().take(4).map(|b| format!("{b:02x}")).collect();
        Ok(format!("rustlook-{id}-"))
    }

    /// Automatic backups of this computer in the chosen folder, the newest first.
    pub async fn backups(&self) -> Result<Vec<BackupFile>> {
        let folder = self.settings().backup.folder;
        if folder.is_empty() {
            return Ok(Vec::new());
        }
        let prefix = self.backup_prefix().await?;
        blocking(move || list(Path::new(&folder), &prefix)).await
    }

    /// Makes a backup in the chosen folder, with the stored password, and deletes the old ones.
    pub async fn back_up_to_folder(&self) -> Result<BackupFile> {
        let _one = self.backup.lock().await;
        let c = self.settings().backup;
        if c.folder.is_empty() {
            return Err(failed(tr("choose the folder of the backups first")));
        }
        // It is not created: a drive that is not connected would be mistaken for an empty folder.
        let folder = PathBuf::from(&c.folder);
        if !folder.is_dir() {
            return Err(failed(trf!("the folder {0} is not available", folder.display())));
        }
        let password = self
            .secrets
            .get(&SecretKind::BackupPassword)
            .await?
            .ok_or_else(|| failed(tr("set the password of the backups first")))?;
        let prefix = self.backup_prefix().await?;
        let (folder2, prefix2) = (folder.clone(), prefix.clone());
        blocking(move || remove_unfinished(&folder2, &prefix2)).await?;
        let name = format!("{prefix}{}.{EXTENSION}", Utc::now().format(DATE_FORMAT));
        self.make_backup(&folder.join(name), &password).await?;
        blocking(move || {
            let mut all = list(&folder, &prefix)?;
            for old in all.drain((c.keep as usize).min(all.len())..) {
                if let Err(e) = std::fs::remove_file(&old.path) {
                    tracing::warn!(error = %e, "could not delete an old backup");
                }
            }
            all.into_iter().next().ok_or_else(|| failed(tr("the backup is not in its folder")))
        })
        .await
    }

    /// Makes the automatic backup if it is time to.
    pub async fn auto_back_up(&self) -> Result<Option<BackupFile>> {
        let c = self.settings().backup;
        if !c.auto || c.folder.is_empty() {
            return Ok(None);
        }
        let last = self.backups().await?.into_iter().next();
        let every = chrono::Duration::days(c.every_days.into());
        if last.is_some_and(|b| Utc::now() - b.created_at < every) {
            return Ok(None);
        }
        self.back_up_to_folder().await.map(Some)
    }

    /// Size of the data that the last restore replaced, if it is still kept.
    pub fn replaced_data(&self) -> Option<u64> {
        let file = self.store().file()?.with_file_name(PREVIOUS_FILE);
        std::fs::metadata(file).ok().map(|m| m.len())
    }

    /// Goes back to the data from before the last restore, the next time Rustlook starts.
    pub fn undo_restore(&self) -> Result<()> {
        let db = self.store().file().ok_or(Error::NoDataDir)?;
        rename_database(&db.with_file_name(PREVIOUS_FILE), &db.with_file_name(PENDING_FILE))?;
        Ok(())
    }

    /// Deletes the data from before the last restore.
    pub fn delete_replaced_data(&self) -> Result<()> {
        let db = self.store().file().ok_or(Error::NoDataDir)?;
        Ok(remove_database(&db.with_file_name(PREVIOUS_FILE))?)
    }
}

/// Deletes what an interrupted automatic backup left behind.
fn remove_unfinished(folder: &Path, prefix: &str) -> Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_str().is_some_and(|n| n.starts_with(prefix) && n.ends_with(".part")) {
            remove_if_exists(&entry.path())?;
        }
    }
    Ok(())
}

fn list(folder: &Path, prefix: &str) -> Result<Vec<BackupFile>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let now = Utc::now();
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let date = name
            .to_str()
            .and_then(|n| n.strip_prefix(prefix)?.strip_suffix(EXTENSION)?.strip_suffix('.'))
            .and_then(|d| NaiveDateTime::parse_from_str(d, DATE_FORMAT).ok())
            .map(|d| d.and_utc());
        // One from the future (the clock was wrong) would stop the next ones.
        let Some(created_at) = date.filter(|d| *d <= now) else { continue };
        found.push(BackupFile { path: entry.path(), created_at, size: entry.metadata()?.len() });
    }
    found.sort_by_key(|b| std::cmp::Reverse(b.created_at));
    Ok(found)
}

/// Opens a backup to see what is in it.
pub async fn read(file: &Path, password: &str) -> Result<BackupSummary> {
    let (file, password) = (file.to_path_buf(), password.to_string());
    blocking(move || rustlook_store::read_backup(&file, &password).map_err(wrong_password)).await
}

/// Checks the backup and leaves it ready for [`apply_restore`]. Nothing changes until then. It
/// does not need the current database, which may be damaged or have lost its key.
pub async fn prepare_restore(
    data_dir: &Path,
    secrets: &dyn SecretStore,
    file: &Path,
    password: &str,
) -> Result<()> {
    create_private_dir(data_dir)?;
    let stored = secrets.get(&SecretKind::DatabaseKey).await?;
    let is_new = stored.is_none();
    let key = match stored {
        Some(k) => k,
        None => rustlook_secrets::generate_key()?,
    };
    let (temp, pending) = (data_dir.join(TEMP_FILE), data_dir.join(PENDING_FILE));
    let (file, password, key2) = (file.to_path_buf(), password.to_string(), key.clone());
    let temp2 = temp.clone();
    blocking(move || {
        remove_database(&temp2)?;
        rustlook_store::unpack_backup(&file, &password, &temp2, &key2).map_err(|e| {
            let _ = remove_database(&temp2);
            wrong_password(e)
        })
    })
    .await?;
    if is_new {
        secrets.set(&SecretKind::DatabaseKey, tr("Rustlook: database key"), &key).await?;
    }
    Ok(rename_database(&temp, &pending)?)
}

/// Puts in place a restored database, with its settings and secrets. To be called at startup,
/// before opening the service. Returns whether there was one.
///
/// If it is interrupted at any point, the next call finishes it.
pub async fn apply_restore(
    data_dir: &Path,
    secrets: Arc<dyn SecretStore>,
    config_file: &Path,
) -> Result<bool> {
    let pending = data_dir.join(PENDING_FILE);
    if !pending.exists() {
        return Ok(false);
    }
    let db = data_dir.join(DB_FILE);
    let key = secrets
        .get(&SecretKind::DatabaseKey)
        .await?
        .ok_or_else(|| Error::MissingDatabaseKey(pending.clone()))?;
    let new = match Store::open(&pending, &key) {
        Ok(s) => s,
        Err(e) => {
            // It would fail every time. The current data is still there.
            remove_database(&pending)?;
            return Err(e.into());
        }
    };
    let current = if db.exists() { Store::open(&db, &key).ok() } else { None };
    if let Some(restored) = new.backup_extras()? {
        // In the database being replaced, its own settings and secrets, to be able to go back.
        let saved = match &current {
            Some(store) => Some((store.backup_extras()?, secrets_of(store)?)),
            None => None,
        };
        let old = match saved {
            // Already there if a previous attempt was interrupted: by now, those in the keyring
            // may be the new ones.
            Some((Some(saved), _)) => Some(saved),
            Some((None, kinds)) => {
                let config = config::load(config_file).unwrap_or_default();
                let old = extras(kinds, secrets.as_ref(), &config).await?;
                if let Some(store) = &current {
                    store.set_backup_extras(Some(&old))?;
                }
                Some(old)
            }
            None => None,
        };
        for s in &restored.secrets {
            if let Some(kind) = SecretKind::from_parts(&s.kind, s.id) {
                secrets.set(&kind, &s.label, &s.value).await?;
            }
        }
        // Those of the accounts that are gone.
        for s in old.iter().flat_map(|o| &o.secrets) {
            let kept = restored.secrets.iter().any(|n| (&n.kind, n.id) == (&s.kind, s.id));
            if let Some(kind) = SecretKind::from_parts(&s.kind, s.id).filter(|_| !kept) {
                secrets.delete(&kind).await?;
            }
        }
        let mut config = config::from_text(&restored.config).map_err(failed)?;
        // The other devices would undo what is being restored.
        config.device_sync.enabled = false;
        new.sync_reset()?;
        config::save(config_file, &config)?;
        let now = Utc::now();
        new.stop_old_sends(now, now - restored.created_at > chrono::Duration::days(1))?;
        // Last: this is what says that all of the above is done.
        new.set_backup_extras(None)?;
    }
    let readable = current.is_some();
    // Closed before renaming them.
    drop(new);
    drop(current);
    if db.exists() {
        let to = if readable {
            data_dir.join(PREVIOUS_FILE)
        } else {
            // It cannot be used to undo, but it is not ours to delete.
            data_dir.join(format!("rustlook-unreadable-{}.db", Utc::now().format(DATE_FORMAT)))
        };
        rename_database(&db, &to)?;
    }
    rename_database(&pending, &db)?;
    tracing::info!("backup restored");
    Ok(true)
}

#[cfg(test)]
#[path = "backup_tests.rs"]
mod tests;
