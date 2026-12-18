// SPDX-License-Identifier: GPL-3.0-or-later
//! Lectura y escritura de `config.toml`.

use crate::{Error, Result};
use rustlook_core::config::Config;
use std::path::{Path, PathBuf};

/// Ruta por defecto: `~/.config/rustlook/config.toml`.
pub fn default_config_path() -> Result<PathBuf> {
    directories::ProjectDirs::from("io.github", "valenciaj", "rustlook")
        .map(|d| d.config_dir().join("config.toml"))
        .ok_or(Error::NoDataDir)
}

/// Lee la configuración. Si el fichero no existe, devuelve la de por defecto.
pub fn load(path: &Path) -> Result<Config> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str::<Config>(&text)
            .map(Config::clamped)
            .map_err(|e| Error::Config(path.into(), e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn save(path: &Path, config: &Config) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text =
        toml::to_string_pretty(config).map_err(|e| Error::Config(path.into(), e.to_string()))?;
    std::fs::write(path, text)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
