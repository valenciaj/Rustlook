// SPDX-License-Identifier: GPL-3.0-or-later
//! Capa de servicios: une la base de datos y el llavero. La usan la app y la API.

use rustlook_core::{Account, AuthMethod, NewAccount, OAuthProvider};
use rustlook_secrets::{SecretKind, SecretStore};
use rustlook_store::Store;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

pub mod actions;
pub mod archive;
mod autoreply;
pub mod calendar;
pub mod cloud;
pub mod config;
pub mod crypto;
pub mod dav;
pub mod drafts;
pub mod feeds;
pub mod graph;
pub mod idle;
pub mod import;
pub mod labels;
mod oauth;
pub mod schedule;
pub mod send;
pub mod spam;
pub mod sync;
pub mod tasks;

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
        "la base de datos {0} existe pero su clave no está en el llavero; \
         restaura el llavero o borra la base de datos para empezar de cero"
    )]
    MissingDatabaseKey(PathBuf),
    #[error("falta la contraseña o el token de la cuenta {0} en el llavero")]
    MissingPassword(i64),
    #[error("hay que volver a autorizar la cuenta {0} (Cuentas → editar → Volver a autorizar)")]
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
    Graph(#[from] graph::Error),
    #[error("no se pudo preparar el directorio de datos: {0}")]
    Io(#[from] std::io::Error),
    #[error("configuración no válida en {0}: {1}")]
    Config(PathBuf, String),
    #[error("no se encontró el directorio de datos del usuario")]
    NoDataDir,
    /// No se puede hacer lo pedido (falta una clave, una carpeta...).
    #[error("{0}")]
    Action(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Directorio de datos por defecto (`~/.local/share/rustlook`).
pub fn default_data_dir() -> Result<PathBuf> {
    directories::ProjectDirs::from("io.github", "valenciaj", "rustlook")
        .map(|d| d.data_dir().to_path_buf())
        .ok_or(Error::NoDataDir)
}

/// Contexto de la aplicación: base de datos cifrada + llavero.
pub struct Service {
    store: Arc<Mutex<Store>>,
    secrets: Arc<dyn SecretStore>,
    insecure_tls: bool,
    oauth_clients: RwLock<HashMap<OAuthProvider, rustlook_oauth::Client>>,
    oauth_refresh: tokio::sync::Mutex<()>,
    dav_sync: tokio::sync::Mutex<()>,
    settings: RwLock<rustlook_core::config::Config>,
    cloud: RwLock<cloud::CloudEndpoints>,
}

impl Service {
    /// Abre (o crea) la base de datos en `data_dir`. La clave se toma del llavero;
    /// si no existe y la base de datos tampoco, se genera y se guarda.
    pub async fn open(data_dir: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        create_private_dir(data_dir)?;
        let db = data_dir.join(DB_FILE);
        let key = match secrets.get(&SecretKind::DatabaseKey).await? {
            Some(k) => k,
            None if db.exists() => return Err(Error::MissingDatabaseKey(db)),
            None => {
                let k = rustlook_secrets::generate_key()?;
                secrets
                    .set(&SecretKind::DatabaseKey, "Rustlook: clave de la base de datos", &k)
                    .await?;
                tracing::info!("clave de base de datos nueva guardada en el llavero");
                k
            }
        };
        let store = Store::open(&db, &key)?;
        let n = store.recover_interrupted_scheduled()?;
        if n > 0 {
            tracing::warn!(n, "envíos programados interrumpidos: quedan como fallidos");
        }
        Ok(Self::new(store, secrets))
    }

    /// Servicio en memoria (tests y demos).
    pub fn in_memory(secrets: Arc<dyn SecretStore>) -> Result<Self> {
        Ok(Self::new(Store::open_in_memory()?, secrets))
    }

    fn new(store: Store, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            secrets,
            insecure_tls: false,
            oauth_clients: RwLock::default(),
            oauth_refresh: tokio::sync::Mutex::new(()),
            dav_sync: tokio::sync::Mutex::new(()),
            settings: RwLock::default(),
            cloud: RwLock::default(),
        }
    }

    /// Acepta cualquier certificado TLS. **Solo para tests** con servidores locales.
    #[doc(hidden)]
    pub fn with_insecure_tls_for_tests(mut self) -> Self {
        self.insecure_tls = true;
        self
    }

    /// Conecta por IMAP con la cuenta (contraseña o token OAuth del llavero).
    pub async fn imap_connect(&self, account: &Account) -> Result<rustlook_mail::imap::ImapClient> {
        use rustlook_mail::imap::ImapClient;
        let credential = self.account_credential(account).await?;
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
        Ok(client)
    }

    /// Ajustes actuales (los de `config.toml`).
    pub fn settings(&self) -> rustlook_core::config::Config {
        self.settings.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Cambia los ajustes al momento (la app llama a esto al cargar y al guardar).
    pub fn set_settings(&self, c: &rustlook_core::config::Config) {
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = c.clone().clamped();
        self.set_oauth_config(&c.oauth);
    }

    pub fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Da de alta una cuenta y guarda su contraseña en el llavero.
    /// Si el llavero falla, la cuenta no se queda a medias.
    pub async fn add_account(&self, new: &NewAccount, password: &str) -> Result<Account> {
        if new.auth != AuthMethod::Password {
            return Err(rustlook_core::Error::Invalid(
                "las cuentas OAuth se añaden desde la aplicación (inicio de sesión en el navegador)"
                    .into(),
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

    /// Cambia los datos de una cuenta y, si se da, su contraseña.
    /// El tipo de autenticación no cambia (`new.auth` se ignora); en cuentas OAuth
    /// tampoco se guarda contraseña.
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

    /// Borra la cuenta, sus datos locales y su contraseña o tokens.
    pub async fn remove_account(&self, id: i64) -> Result<()> {
        let auth = self.store().account(id)?.auth;
        self.store().delete_account(id)?;
        let kind = match auth {
            AuthMethod::Password => SecretKind::AccountPassword { account_id: id },
            AuthMethod::OAuth { .. } => SecretKind::OAuthTokens { account_id: id },
        };
        if let Err(e) = self.secrets.delete(&kind).await {
            tracing::warn!(error = %e, id, "no se pudo borrar el secreto del llavero");
        }
        Ok(())
    }

    /// Cambia las flags de un mensaje en local y en el servidor.
    pub async fn set_message_flags(
        &self,
        message_id: i64,
        flags: rustlook_core::Flags,
    ) -> Result<()> {
        let (account, path, uid) = {
            let store = self.store();
            let m = store.message(message_id)?;
            if m.flags == flags {
                return Ok(());
            }
            store.set_flags(message_id, flags)?;
            let f = store.folder(m.folder_id)?;
            (store.account(f.account_id)?, f.path, m.uid)
        };
        let mut client = self.imap_connect(&account).await?;
        client.select(&path).await?;
        client.store_flags(uid, flags).await?;
        let _ = client.logout().await;
        Ok(())
    }

    /// Crea un token de API y devuelve el secreto (solo se muestra esta vez).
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

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(test)]
mod tests;
