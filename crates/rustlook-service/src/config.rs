// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading and writing `config.toml`.

use crate::{Error, Result, Service};
use rustlook_core::config::Config;
use std::path::{Path, PathBuf};

/// Default path: `~/.config/rustlook/config.toml`.
pub fn default_config_path() -> Result<PathBuf> {
    directories::ProjectDirs::from("io.github", "valenciaj", "rustlook")
        .map(|d| d.config_dir().join("config.toml"))
        .ok_or(Error::NoDataDir)
}

/// Reads the configuration. If the file does not exist, returns the default one.
pub fn load(path: &Path) -> Result<Config> {
    match std::fs::read_to_string(path) {
        Ok(text) => from_text(&text).map_err(|e| Error::Config(path.into(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn from_text(text: &str) -> std::result::Result<Config, String> {
    toml::from_str::<Config>(text).map(Config::clamped).map_err(|e| e.to_string())
}

pub(crate) fn to_text(config: &Config) -> std::result::Result<String, String> {
    toml::to_string_pretty(config).map_err(|e| e.to_string())
}

pub fn save(path: &Path, config: &Config) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = to_text(config).map_err(|e| Error::Config(path.into(), e))?;
    std::fs::write(path, text)?;
    Ok(())
}

impl Service {
    /// File in which [`change_settings`](Self::change_settings) saves the settings.
    pub fn set_config_file(&self, path: PathBuf) {
        *self.config_file.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
    }

    /// The settings in `config.toml`, or those in use if there is no file or it is broken.
    pub(crate) fn saved_settings(&self) -> Config {
        let file = self.config_file.lock().unwrap_or_else(|e| e.into_inner()).clone();
        file.and_then(|path| load(&path).ok()).unwrap_or_else(|| self.settings())
    }

    /// Changes the settings now and in `config.toml`. `change` is applied to each of them, so
    /// that nothing else changes in the file, which may have been edited by hand.
    pub fn change_settings(&self, change: impl Fn(&Config) -> Result<Config>) -> Result<Config> {
        // Held until the end: two changes at once must not undo each other.
        let file = self.config_file.lock().unwrap_or_else(|e| e.into_inner());
        let new = change(&self.settings())?.clamped();
        if let Some(path) = file.as_deref() {
            save(path, &change(&load(path)?)?.clamped())?;
        }
        self.set_settings(&new);
        Ok(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_only_what_is_asked_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[mail]\npage_size = 300\n").unwrap();
        let svc =
            Service::in_memory(std::sync::Arc::new(rustlook_secrets::MemorySecrets::default()))
                .unwrap();
        svc.set_config_file(path.clone());
        let change = |days| {
            move |c: &Config| {
                let mut c = c.clone();
                c.calendar.agenda_days = days;
                Ok(c)
            }
        };
        assert_eq!(svc.change_settings(change(500)).unwrap().calendar.agenda_days, 60);
        assert_eq!(svc.settings().calendar.agenda_days, 60);
        let saved = load(&path).unwrap();
        assert_eq!((saved.calendar.agenda_days, saved.mail.page_size), (60, 300));

        // With a broken file nothing changes.
        std::fs::write(&path, "[mail").unwrap();
        assert!(matches!(svc.change_settings(change(3)), Err(Error::Config(..))));
        assert_eq!(svc.settings().calendar.agenda_days, 60);
    }

    #[test]
    fn missing_file_gives_defaults_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/config.toml");
        assert_eq!(load(&path).unwrap(), Config::default());

        let mut c = Config::default();
        c.api.network = true;
        c.api.port = 9000;
        save(&path, &c).unwrap();
        assert_eq!(load(&path).unwrap(), c);
    }

    #[test]
    fn partial_file_and_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[api]\nport = 9100\n").unwrap();
        let c = load(&path).unwrap();
        assert_eq!((c.api.port, c.api.network, c.api.enabled), (9100, false, true));

        std::fs::write(&path, "[api]\nport = \"no\"\n").unwrap();
        assert!(matches!(load(&path), Err(Error::Config(..))));
    }
}
