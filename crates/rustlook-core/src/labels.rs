// SPDX-License-Identifier: GPL-3.0-or-later
//! Etiquetas de colores y carpetas virtuales (búsquedas guardadas).
//!
//! Cada etiqueta corresponde a una palabra clave IMAP (RFC 3501 §2.3.2), igual
//! que en Thunderbird: las cinco de serie usan `$label1`…`$label5`, así que las
//! etiquetas puestas en Thunderbird se ven aquí y al revés.

use serde::{Deserialize, Serialize};

/// Etiqueta de color.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub id: i64,
    pub name: String,
    /// Color en formato `#rrggbb`.
    pub color: String,
    /// Palabra clave IMAP que la representa en el servidor.
    pub keyword: String,
    pub position: i64,
}

/// Datos para crear o cambiar una etiqueta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewLabel {
    pub name: String,
    pub color: String,
}

impl NewLabel {
    /// Comprueba nombre y color; devuelve el nombre sin espacios sobrantes.
    pub fn validate(&self) -> crate::Result<String> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(crate::Error::Invalid(
                "el nombre de la etiqueta va de 1 a 64 letras".into(),
            ));
        }
        if !valid_color(&self.color) {
            return Err(crate::Error::Invalid(format!(
                "color no válido: {} (usa #rrggbb)",
                self.color
            )));
        }
        Ok(name.to_string())
    }
}

/// Etiquetas que se crean la primera vez (las mismas palabras clave que Thunderbird).
pub const DEFAULT_LABELS: [(&str, &str, &str); 5] = [
    ("Importante", "#e01b24", "$label1"),
    ("Trabajo", "#ff7800", "$label2"),
    ("Personal", "#2ec27e", "$label3"),
    ("Por hacer", "#3584e4", "$label4"),
    ("Más tarde", "#9141ac", "$label5"),
];

/// Paleta que ofrece la app (colores de GNOME).
pub const PALETTE: [&str; 10] = [
    "#e01b24", "#ff7800", "#f6d32d", "#2ec27e", "#26a269", "#3584e4", "#1c71d8", "#9141ac",
    "#986a44", "#77767b",
];

/// `#rrggbb` en hexadecimal.
pub fn valid_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Palabra clave IMAP para una etiqueta nueva: el nombre en minúsculas, sin
/// acentos y solo con caracteres permitidos en un átomo IMAP (como Thunderbird).
pub fn keyword_for(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        let c = match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        };
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '$') {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() { "etiqueta".into() } else { out }
}

/// ¿Es una palabra clave que guardamos? Las flags del sistema (`\Seen`…) no.
pub fn is_keyword(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('\\')
        && s.chars().all(|c| c.is_ascii_graphic() && !"(){%*\"]".contains(c))
}

/// Carpeta virtual: una búsqueda guardada que se muestra en la barra lateral.
/// Todos los criterios se combinan con Y.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub id: i64,
    pub name: String,
    #[serde(flatten)]
    pub criteria: SearchCriteria,
    pub position: i64,
}

/// Criterios de una carpeta virtual.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchCriteria {
    /// Texto libre; admite `de:`, `para:`, `asunto:` y `cuerpo:` (o `from:`,
    /// `to:`, `subject:`, `body:`). Vacío: cualquier mensaje.
    pub query: String,
    /// Solo esta cuenta (`None`: todas).
    pub account_id: Option<i64>,
    /// Solo mensajes con esta etiqueta.
    pub label_id: Option<i64>,
    pub unread_only: bool,
    pub flagged_only: bool,
    pub attachments_only: bool,
    /// Solo los de los últimos N días (`None`: sin límite).
    pub newer_than_days: Option<u32>,
    /// Incluir Papelera y Correo no deseado.
    pub include_trash: bool,
}

/// Datos para crear o cambiar una carpeta virtual.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewSavedSearch {
    pub name: String,
    #[serde(flatten)]
    pub criteria: SearchCriteria,
}

impl NewSavedSearch {
    pub fn validate(&self) -> crate::Result<String> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(crate::Error::Invalid(
                "el nombre de la carpeta va de 1 a 64 letras".into(),
            ));
        }
        Ok(name.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords() {
        assert_eq!(keyword_for("Facturas 2026"), "facturas_2026");
        assert_eq!(keyword_for("  Revisión ¡ya! "), "revision_ya");
        assert_eq!(keyword_for("¿?"), "etiqueta");
        assert!(is_keyword("$label1") && is_keyword("NonJunk"));
        assert!(!is_keyword("\\Seen") && !is_keyword("a b"));
    }

    #[test]
    fn colors_and_names() {
        assert!(valid_color("#3584e4") && !valid_color("3584e4") && !valid_color("#zzzzzz"));
        let bad = NewLabel { name: " ".into(), color: "#000000".into() };
        assert!(bad.validate().is_err());
        let ok = NewLabel { name: " Viajes ".into(), color: "#000000".into() };
        assert_eq!(ok.validate().unwrap(), "Viajes");
    }

    #[test]
    fn saved_search_json_is_flat() {
        let s: NewSavedSearch = serde_json::from_value(serde_json::json!({
            "name": "Sin leer", "unread_only": true
        }))
        .unwrap();
        assert!(s.criteria.unread_only && s.criteria.query.is_empty());
    }
}
