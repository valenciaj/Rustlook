// SPDX-License-Identifier: GPL-3.0-or-later
//! Noticias: canales RSS/Atom y sus entradas, como en Thunderbird.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Canal suscrito.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feed {
    pub id: i64,
    /// Dirección del canal (RSS, Atom o JSON Feed).
    pub url: String,
    pub title: String,
    /// Página web del canal.
    pub site_url: Option<String>,
    pub description: String,
    /// Carpeta donde se agrupa en la barra lateral (`None` = sin carpeta).
    pub folder: Option<String>,
    /// Minutos entre comprobaciones de este canal (`None` = los de Preferencias).
    pub update_minutes: Option<u32>,
    /// No se comprueba solo (sí a mano).
    pub paused: bool,
    pub last_checked: Option<DateTime<Utc>>,
    /// Error de la última comprobación.
    pub last_error: Option<String>,
    pub unread: u32,
    pub total: u32,
}

/// Datos que puede cambiar el usuario de un canal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedUpdate {
    /// Nombre propio (vacío = el que dé el canal).
    pub title: Option<String>,
    /// `Some("")` quita la carpeta.
    pub folder: Option<String>,
    /// `Some(0)` vuelve a los minutos de Preferencias.
    pub update_minutes: Option<u32>,
    pub paused: Option<bool>,
    pub url: Option<String>,
}

/// Entrada (noticia) de un canal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedItem {
    pub id: i64,
    pub feed_id: i64,
    pub title: String,
    pub link: Option<String>,
    pub author: Option<String>,
    /// Fecha de publicación (o, si el canal no la da, cuándo se descargó).
    pub date: DateTime<Utc>,
    pub is_read: bool,
    pub is_starred: bool,
}

/// Qué entradas listar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedFilter {
    #[default]
    All,
    Unread,
    Starred,
}

/// Resultado de comprobar un canal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedRefresh {
    pub feed_id: i64,
    /// Entradas nuevas.
    pub new_items: u32,
    /// El servidor dijo que no había cambios (ETag / Last-Modified).
    pub not_modified: bool,
    pub error: Option<String>,
}

/// Valida la dirección de un canal: solo http(s).
pub fn validate_feed_url(url: &str) -> crate::Result<String> {
    let u = url.trim();
    let u = if let Some(rest) = u.strip_prefix("feed://") {
        format!("https://{rest}")
    } else if !u.contains("://") && u.contains('.') && !u.contains(' ') {
        format!("https://{u}")
    } else {
        u.to_string()
    };
    let lower = u.to_ascii_lowercase();
    let host = lower.split_once("://").map(|(_, r)| r.split(['/', '?', '#']).next().unwrap_or(""));
    if !(lower.starts_with("http://") || lower.starts_with("https://"))
        || host.is_none_or(str::is_empty)
    {
        return Err(crate::Error::Invalid(format!("dirección de canal no válida: {url}")));
    }
    Ok(u)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(
            validate_feed_url(" blog.example.com/rss ").unwrap(),
            "https://blog.example.com/rss"
        );
        assert_eq!(validate_feed_url("feed://a.example/x").unwrap(), "https://a.example/x");
        assert_eq!(validate_feed_url("http://a.example").unwrap(), "http://a.example");
        assert!(validate_feed_url("file:///etc/passwd").is_err());
        assert!(validate_feed_url("https://").is_err());
        assert!(validate_feed_url("hola").is_err());
    }
}
