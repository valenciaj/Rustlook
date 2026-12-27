// SPDX-License-Identifier: GPL-3.0-or-later
//! Coloured labels and virtual folders (saved searches).
//!
//! Each label maps to an IMAP keyword (RFC 3501 §2.3.2), just like in
//! Thunderbird: the five built-in ones use `$label1`…`$label5`, so labels set
//! in Thunderbird show up here and vice versa.

use chrono::{Datelike, NaiveDate};
use rustlook_i18n::{msg, tr, trf};
use serde::{Deserialize, Serialize};

/// Coloured label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub id: i64,
    pub name: String,
    /// Colour in `#rrggbb` format.
    pub color: String,
    /// IMAP keyword that represents it on the server.
    pub keyword: String,
    pub position: i64,
}

/// Data to create or change a label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewLabel {
    pub name: String,
    pub color: String,
}

impl NewLabel {
    /// Checks name and colour; returns the name without surrounding spaces.
    pub fn validate(&self) -> crate::Result<String> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(crate::Error::Invalid(
                tr("the label name must have 1 to 64 characters").into(),
            ));
        }
        if !valid_color(&self.color) {
            return Err(crate::Error::Invalid(trf!(
                "invalid colour: {} (use #rrggbb)",
                self.color
            )));
        }
        Ok(name.to_string())
    }
}

/// Labels created the first time (same keywords as Thunderbird).
pub const DEFAULT_LABELS: [(&str, &str, &str); 5] = [
    (msg!("Important"), "#e01b24", "$label1"),
    (msg!("Work"), "#ff7800", "$label2"),
    ("Personal", "#2ec27e", "$label3"),
    (msg!("To-do"), "#3584e4", "$label4"),
    (msg!("Later"), "#9141ac", "$label5"),
];

/// Palette offered by the app (GNOME colours).
pub const PALETTE: [&str; 10] = [
    "#e01b24", "#ff7800", "#f6d32d", "#2ec27e", "#26a269", "#3584e4", "#1c71d8", "#9141ac",
    "#986a44", "#77767b",
];

/// `#rrggbb` in hexadecimal.
pub fn valid_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// IMAP keyword for a new label: the name in lowercase, without accents and only with
/// characters allowed in an IMAP atom (like Thunderbird).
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

/// Is it a keyword we store? System flags (`\Seen`…) are not.
pub fn is_keyword(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('\\')
        && s.chars().all(|c| c.is_ascii_graphic() && !"(){%*\"]".contains(c))
}

/// Virtual folder: a saved search shown in the sidebar. All the criteria are combined with
/// AND.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub id: i64,
    pub name: String,
    #[serde(flatten)]
    pub criteria: SearchCriteria,
    pub position: i64,
}

/// Criteria of a search or a virtual folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchCriteria {
    /// Free text; accepts `from:`, `to:`, `subject:` and `body:` (or the Spanish `de:`, `para:`,
    /// `asunto:`, `cuerpo:`). Empty: any message.
    pub query: String,
    /// Only this account (`None`: all of them).
    pub account_id: Option<i64>,
    /// Only messages with this label.
    pub label_id: Option<i64>,
    pub unread_only: bool,
    pub flagged_only: bool,
    pub attachments_only: bool,
    /// Only those from the last N days (`None`: no limit).
    pub newer_than_days: Option<u32>,
    /// Include Trash and Junk.
    pub include_trash: bool,
    /// Words of the sender's name or address.
    pub sender: String,
    /// Words of the name or address of someone in To or Cc.
    pub recipient: String,
    /// From this day on, in local time.
    pub date_from: Option<NaiveDate>,
    /// Until the end of this day, in local time.
    pub date_to: Option<NaiveDate>,
    /// Smallest and largest size of the whole message, in bytes.
    pub min_size: Option<i64>,
    pub max_size: Option<i64>,
}

impl SearchCriteria {
    /// Checks that the ranges make sense.
    pub fn validate(&self) -> crate::Result<()> {
        let bad = |m: &str| Err(crate::Error::Invalid(m.into()));
        // Dates are compared as text, which needs four-digit years.
        let days = [self.date_from, self.date_to];
        if days.iter().flatten().any(|d| !(1..=9998).contains(&d.year())) {
            return bad(tr("the date is out of range"));
        }
        if matches!(days, [Some(from), Some(to)] if from > to) {
            return bad(tr("the first date is after the last one"));
        }
        if [self.min_size, self.max_size].into_iter().flatten().any(|n| n < 0) {
            return bad(tr("the size cannot be negative"));
        }
        if matches!((self.min_size, self.max_size), (Some(min), Some(max)) if min > max) {
            return bad(tr("the minimum size is larger than the maximum"));
        }
        Ok(())
    }
}

/// Data to create or change a virtual folder.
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
                tr("the folder name must have 1 to 64 characters").into(),
            ));
        }
        self.criteria.validate()?;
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

    #[test]
    fn criteria_ranges() {
        let day = |s: &str| Some(s.parse::<NaiveDate>().unwrap());
        let ok = SearchCriteria {
            date_from: day("2026-12-01"),
            date_to: day("2026-12-01"),
            min_size: Some(5),
            max_size: Some(5),
            ..Default::default()
        };
        assert!(ok.validate().is_ok());
        for bad in [
            SearchCriteria { date_to: day("2026-11-30"), ..ok.clone() },
            SearchCriteria { date_to: day("9999-01-01"), ..ok.clone() },
            SearchCriteria { max_size: Some(4), ..ok.clone() },
            SearchCriteria { min_size: Some(-1), ..ok.clone() },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }
}
