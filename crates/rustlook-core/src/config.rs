// SPDX-License-Identifier: GPL-3.0-or-later
//! Configuración de la aplicación.

use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// Configuración general (`~/.config/rustlook/config.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub api: ApiConfig,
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
    fn network_requires_token() {
        let c = ApiConfig { network: true, ..Default::default() };
        assert_eq!(c.listen_addr(), "0.0.0.0:8765".parse().unwrap());
        assert!(c.requires_token());
    }
}
