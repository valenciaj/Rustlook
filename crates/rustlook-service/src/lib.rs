// SPDX-License-Identifier: GPL-3.0-or-later
//! Service layer: joins the database and the keyring. Used by the app and the API.

use rustlook_core::{Account, AuthMethod, NewAccount, OAuthProvider};
use rustlook_i18n::{tr, trf};
use rustlook_secrets::{SecretKind, SecretStore};
use rustlook_store::Store;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

pub mod actions;
mod aliases;
pub mod archive;
mod autoreply;
pub mod avatars;
pub mod backup;
pub mod bulk;
pub mod calendar;
pub mod checks;
pub mod cloud;
pub mod config;
pub mod contacts;
pub mod crypto;
mod dangerous_sites;
pub mod dav;
mod device_place;
pub mod device_sync;
pub mod drafts;
pub mod export;
pub mod feeds;
pub mod flags;
pub mod folders;
pub mod graph;
pub mod idle;
pub mod import;
pub mod invitations;
mod jmap;
pub mod labels;
pub mod live;
pub mod notes;
pub mod notices;
mod oauth;
pub mod phishing;
pub mod pim_files;
pub mod receipts;
pub mod reminders;
pub mod reply;
pub mod schedule;
pub mod send;
pub mod snooze;
pub mod spam;
pub mod storage;
pub mod storage_move;
pub mod sync;
pub mod task_lists;
pub mod tasks;
pub mod translate;
pub mod unsubscribe;
pub mod webhooks;

const DB_FILE: &str = "rustlook.db";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Store(#[from] rustlook_store::Error),
    #[error(transparent)]
    Secrets(#[from] rustlook_secrets::Error),
    #[error(transparent)]
    Invalid(#[from] rustlook_core::Error),
    #[error(
        "{}", trf!("the database {0} exists but its key is not in the keyring; restore the keyring or \
            delete the database to start from scratch", .0.display())
    )]
    MissingDatabaseKey(PathBuf),
    #[error("{}", trf!("the password or token of the account {0} is missing from the keyring", .0))]
    MissingPassword(i64),
    #[error("{}", trf!("the account {0} must be authorised again (Accounts → edit → Reauthorise)", .0))]
    ReauthRequired(i64),
    #[error(transparent)]
    OAuth(#[from] rustlook_oauth::Error),
    #[error(transparent)]
    Mail(#[from] rustlook_mail::Error),
    #[error(transparent)]
    Import(#[from] rustlook_import::Error),
    #[error("CalDAV/CardDAV: {0}")]
    Dav(#[from] rustlook_dav::Error),
    #[error(transparent)]
    Storage(#[from] rustlook_s3::Error),
    /// An attachment of the storage could not be encrypted or decrypted.
    #[error(transparent)]
    Crypto(#[from] rustlook_crypto::Error),
    /// The service that detects the language or the one that translates failed.
    #[error("{0}")]
    Translation(String),
    #[error(transparent)]
    Graph(#[from] graph::Error),
    #[error("{}", trf!("could not prepare the data directory: {0}", .0))]
    Io(#[from] std::io::Error),
    #[error("{}", trf!("invalid configuration in {0}: {1}", .0.display(), .1))]
    Config(PathBuf, String),
    #[error("{}", tr("the user's data directory was not found"))]
    NoDataDir,
    /// The place chosen to sync the devices already has something else.
    #[error("{}", tr("other devices are already syncing there"))]
    SyncInUse,
    /// The request cannot be carried out (a key or a folder is missing...).
    #[error("{0}")]
    Action(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Default data directory: `~/.local/share/rustlook`, or `%LOCALAPPDATA%` on Windows (the database
/// is too large for the roaming profile).
pub fn default_data_dir() -> Result<PathBuf> {
    directories::ProjectDirs::from("io.github", "valenciaj", "rustlook")
        .map(|d| d.data_local_dir().to_path_buf())
        .ok_or(Error::NoDataDir)
}

/// Default folder for temporary copies: `~/.cache/rustlook`, or `%LOCALAPPDATA%` on Windows.
pub fn default_cache_dir() -> Result<PathBuf> {
    directories::ProjectDirs::from("io.github", "valenciaj", "rustlook")
        .map(|d| d.cache_dir().to_path_buf())
        .ok_or(Error::NoDataDir)
}

/// Application context: encrypted database + keyring.
pub struct Service {
    store: Arc<Mutex<Store>>,
    secrets: Arc<dyn SecretStore>,
    insecure_tls: bool,
    oauth_clients: RwLock<HashMap<OAuthProvider, rustlook_oauth::Client>>,
    oauth_refresh: tokio::sync::Mutex<()>,
    dav_sync: tokio::sync::Mutex<()>,
    /// Something of a calendar or address book has changed here (see `live.rs`).
    pim_changed: Arc<tokio::sync::Notify>,
    /// Taken while the list of folders changes, here or on the server.
    folder_list: tokio::sync::Mutex<()>,
    storage_sync: tokio::sync::Mutex<()>,
    device_sync: tokio::sync::Mutex<()>,
    /// Read while sharing files; written when the bucket is changed for another one.
    storage_bucket: tokio::sync::RwLock<()>,
    settings: RwLock<rustlook_core::config::Config>,
    cloud: RwLock<cloud::CloudEndpoints>,
    /// `config.toml`, if the settings are kept in a file.
    config_file: Mutex<Option<PathBuf>>,
    spelling: checks::Spelling,
    /// Taken while a backup is being made.
    backup: tokio::sync::Mutex<()>,
    /// Message-IDs that must not be notified (again): see `notices.rs`.
    noticed: Mutex<HashSet<String>>,
    webhooks: webhooks::State,
    /// See `dangerous_sites.rs`.
    dangerous_sites: RwLock<Option<rustlook_phishing::DangerousList>>,
    translation: translate::State,
}

impl Service {
    /// Opens (or creates) the database in `data_dir`. The key is taken from the keyring; if
    /// neither it nor the database exists, it is generated and stored.
    pub async fn open(data_dir: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        create_private_dir(data_dir)?;
        let db = data_dir.join(DB_FILE);
        let key = match secrets.get(&SecretKind::DatabaseKey).await? {
            Some(k) => k,
            None if db.exists() => return Err(Error::MissingDatabaseKey(db)),
            None => {
                let k = rustlook_secrets::generate_key()?;
                secrets.set(&SecretKind::DatabaseKey, tr("Rustlook: database key"), &k).await?;
                tracing::info!("new database key stored in the keyring");
                k
            }
        };
        let store = Store::open(&db, &key)?;
        let n = store.recover_interrupted_scheduled()?;
        if n > 0 {
            tracing::warn!(n, "interrupted scheduled messages: marked as failed");
        }
        Ok(Self::new(store, secrets))
    }

    /// In-memory service (tests and demos).
    pub fn in_memory(secrets: Arc<dyn SecretStore>) -> Result<Self> {
        Ok(Self::new(Store::open_in_memory()?, secrets))
    }

    fn new(mut store: Store, secrets: Arc<dyn SecretStore>) -> Self {
        let pim_changed = Arc::new(tokio::sync::Notify::new());
        store.on_pim_change({
            let n = pim_changed.clone();
            move || n.notify_one()
        });
        let webhooks = webhooks::State::default();
        let wake = webhooks.wake.clone();
        if let Err(e) = store.on_webhook_queued(move || wake.notify_one()) {
            tracing::warn!(error = %e, "webhooks will only be sent once a minute");
        }
        Self {
            store: Arc::new(Mutex::new(store)),
            secrets,
            insecure_tls: false,
            oauth_clients: RwLock::default(),
            oauth_refresh: tokio::sync::Mutex::new(()),
            dav_sync: tokio::sync::Mutex::new(()),
            pim_changed,
            folder_list: tokio::sync::Mutex::new(()),
            storage_sync: tokio::sync::Mutex::new(()),
            device_sync: tokio::sync::Mutex::new(()),
            storage_bucket: tokio::sync::RwLock::new(()),
            settings: RwLock::default(),
            cloud: RwLock::default(),
            config_file: Mutex::default(),
            spelling: checks::Spelling::default(),
            backup: tokio::sync::Mutex::new(()),
            noticed: Mutex::default(),
            webhooks,
            dangerous_sites: RwLock::default(),
            translation: translate::State::default(),
        }
    }

    /// Accepts any TLS certificate. **Only for tests** with local servers.
    #[doc(hidden)]
    pub fn with_insecure_tls_for_tests(mut self) -> Self {
        self.insecure_tls = true;
        self
    }

    /// Connects to the account's mail, over IMAP or JMAP, with its password or OAuth token from
    /// the keyring.
    pub async fn imap_connect(&self, account: &Account) -> Result<rustlook_mail::MailClient> {
        use rustlook_mail::{imap::ImapClient, jmap::JmapClient};
        let credential = self.account_credential(account).await?;
        if let Some(server) = &account.jmap {
            let numbers =
                jmap::AccountNumbers { store: self.store.clone(), account_id: account.id };
            let client =
                JmapClient::connect(server, &credential, Arc::new(numbers), self.insecure_tls);
            return Ok(client.await?.into());
        }
        let client = if self.insecure_tls {
            let tls = native_tls::TlsConnector::builder()
                .danger_accept_invalid_certs(true)
                .danger_accept_invalid_hostnames(true)
                .build()
                .map_err(rustlook_mail::Error::from)?;
            ImapClient::connect_with(&account.imap, &credential, tls).await?
        } else {
            ImapClient::connect(&account.imap, &credential).await?
        };
        Ok(client.into())
    }

    /// Current settings (those in `config.toml`).
    pub fn settings(&self) -> rustlook_core::config::Config {
        self.settings.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Changes the settings right away (the app calls this on load and on save).
    pub fn set_settings(&self, c: &rustlook_core::config::Config) {
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = c.clone().clamped();
        self.set_oauth_config(&c.oauth);
    }

    pub fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds an account and stores its password in the keyring. If the keyring fails, the account
    /// is not left half-created.
    pub async fn add_account(&self, new: &NewAccount, password: &str) -> Result<Account> {
        if new.auth != AuthMethod::Password {
            return Err(rustlook_core::Error::Invalid(
                tr("OAuth accounts are added from the application (browser sign-in)").into(),
            )
            .into());
        }
        new.validate()?;
        let account = self.store().create_account(new)?;
        let kind = SecretKind::AccountPassword { account_id: account.id };
        let label = format!("Rustlook: {}", account.email);
        if let Err(e) = self.secrets.set(&kind, &label, password).await {
            let _ = self.store().delete_account(account.id);
            return Err(e.into());
        }
        Ok(account)
    }

    /// Changes the data of an account and, if given, its password. The authentication type does
    /// not change (`new.auth` is ignored); no password is stored for OAuth accounts either.
    pub async fn update_account(
        &self,
        id: i64,
        new: &NewAccount,
        password: Option<&str>,
    ) -> Result<Account> {
        new.validate()?;
        let auth = self.store().account(id)?.auth;
        let account = self.store().update_account(id, &NewAccount { auth, ..new.clone() })?;
        if let Some(pw) = password.filter(|p| !p.is_empty() && auth == AuthMethod::Password) {
            let kind = SecretKind::AccountPassword { account_id: id };
            self.secrets.set(&kind, &format!("Rustlook: {}", account.email), pw).await?;
        }
        Ok(account)
    }

    /// Deletes the account, its local data and its password or tokens.
    pub async fn remove_account(&self, id: i64) -> Result<()> {
        let auth = self.store().account(id)?.auth;
        self.store().delete_account(id)?;
        let kind = match auth {
            AuthMethod::Password => SecretKind::AccountPassword { account_id: id },
            AuthMethod::OAuth { .. } => SecretKind::OAuthTokens { account_id: id },
        };
        if let Err(e) = self.secrets.delete(&kind).await {
            tracing::warn!(error = %e, id, "could not delete the secret from the keyring");
        }
        Ok(())
    }

    /// Creates an API token and returns the secret (shown only this once).
    pub fn create_api_token(&self, name: &str) -> Result<String> {
        let token = format!("rl_{}", rustlook_secrets::generate_key()?);
        self.store().add_api_token(name, &token)?;
        Ok(token)
    }

    pub async fn account_password(&self, id: i64) -> Result<String> {
        self.secrets
            .get(&SecretKind::AccountPassword { account_id: id })
            .await?
            .ok_or(Error::MissingPassword(id))
    }
}

/// Creates a folder that only the user can read.
#[cfg(unix)]
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// On Windows the user's profile is already private to the user.
#[cfg(not(unix))]
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests;
