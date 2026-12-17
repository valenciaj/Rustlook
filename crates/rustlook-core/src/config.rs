// SPDX-License-Identifier: GPL-3.0-or-later
//! Configuración de la aplicación.

use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// Configuración general (`~/.config/rustlook/config.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub api: ApiConfig,
    /// Aplicaciones OAuth registradas en Google y Microsoft.
    pub oauth: OAuthConfig,
}

/// Credenciales de cliente OAuth. Vacías: se usan las incluidas al compilar, si las hay
/// (variables `RUSTLOOK_GOOGLE_CLIENT_ID`, `RUSTLOOK_GOOGLE_CLIENT_SECRET` y
/// `RUSTLOOK_MICROSOFT_CLIENT_ID`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuthConfig {
    pub google: OAuthApp,
    pub microsoft: OAuthApp,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuthApp {
    pub client_id: String,
    pub client_secret: String,
}

impl OAuthConfig {
    /// Client ID y secreto efectivos del proveedor (`None` si no hay client ID).
    pub fn app(&self, provider: crate::OAuthProvider) -> Option<OAuthApp> {
        use crate::OAuthProvider::*;
        let (conf, id, secret) = match provider {
            Google => (
                &self.google,
                option_env!("RUSTLOOK_GOOGLE_CLIENT_ID"),
                option_env!("RUSTLOOK_GOOGLE_CLIENT_SECRET"),
            ),
            Microsoft => (&self.microsoft, option_env!("RUSTLOOK_MICROSOFT_CLIENT_ID"), None),
        };
        if !conf.client_id.trim().is_empty() {
            return Some(conf.clone());
        }
        let id = id.filter(|s| !s.is_empty())?;
        Some(OAuthApp { client_id: id.into(), client_secret: secret.unwrap_or_default().into() })
    }
}

/// Exposición de la API REST.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiConfig {
    pub enabled: bool,
    /// `false` (por defecto): solo 127.0.0.1. `true`: escucha en `bind`, con token obligatorio.
    pub network: bool,
    pub bind: IpAddr,
    pub port: u16,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self { enabled: true, network: false, bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED), port: 8765 }
    }
}

impl ApiConfig {
    /// Dirección efectiva: en modo local siempre 127.0.0.1, ignore lo que diga `bind`.
    pub fn listen_addr(&self) -> SocketAddr {
        let ip = if self.network { self.bind } else { IpAddr::V4(Ipv4Addr::LOCALHOST) };
        SocketAddr::new(ip, self.port)
    }

    /// En modo red la autenticación por token es obligatoria.
    pub fn requires_token(&self) -> bool {
        self.network
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_by_default() {
        let c = ApiConfig::default();
        assert_eq!(c.listen_addr(), "127.0.0.1:8765".parse().unwrap());
        assert!(!c.requires_token());
    }

    #[test]
    fn oauth_app_from_config() {
        let mut c = OAuthConfig::default();
        c.google.client_id = "gid".into();
        c.google.client_secret = "gsec".into();
        let g = c.app(crate::OAuthProvider::Google).unwrap();
        assert_eq!((g.client_id.as_str(), g.client_secret.as_str()), ("gid", "gsec"));
        if option_env!("RUSTLOOK_MICROSOFT_CLIENT_ID").is_none() {
            assert_eq!(c.app(crate::OAuthProvider::Microsoft), None);
        }
    }

    #[test]
    fn network_requires_token() {
        let c = ApiConfig { network: true, ..Default::default() };
        assert_eq!(c.listen_addr(), "0.0.0.0:8765".parse().unwrap());
        assert!(c.requires_token());
    }
}
