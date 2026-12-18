// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendario y contactos (Fase 4). Siguen la forma de iCalendar (RFC 5545) y vCard
//! (RFC 6350) para poder sincronizarlos con CalDAV/CardDAV, Google y Microsoft.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Calendario. Sin `account_id` es local (solo en este equipo).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Calendar {
    pub id: i64,
    #[serde(flatten)]
    pub calendar: NewCalendar,
    /// Cuenta CalDAV con la que se sincroniza, si la hay.
    #[serde(default)]
    pub dav_account_id: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewCalendar {
    pub name: String,
    /// Color en `#rrggbb`.
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub account_id: Option<i64>,
    /// URL de la colección remota (CalDAV) o id del calendario en Google/Microsoft.
    #[serde(default)]
    pub remote_id: Option<String>,
}

/// Evento. Las horas van en UTC; un evento de día completo usa 00:00 UTC y `end`
/// exclusivo (como DTEND con VALUE=DATE).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: i64,
    #[serde(flatten)]
    pub event: NewEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewEvent {
    pub calendar_id: i64,
    /// UID de iCalendar; si se deja vacío se genera.
    #[serde(default)]
    pub uid: String,
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub location: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    #[serde(default)]
    pub all_day: bool,
    /// Regla de repetición RFC 5545 sin el prefijo `RRULE:` (p. ej. `FREQ=WEEKLY`).
    #[serde(default)]
    pub rrule: Option<String>,
}

impl NewEvent {
    pub fn validate(&self) -> crate::Result<()> {
        let invalid = |m: &str| Err(crate::Error::Invalid(m.into()));
        if self.summary.trim().is_empty() {
            return invalid("el evento necesita un título");
        }
        if self.end < self.start {
            return invalid("el evento termina antes de empezar");
        }
        if let Some(r) = &self.rrule
            && !r.trim().to_ascii_uppercase().starts_with("FREQ=")
            && !r.to_ascii_uppercase().contains(";FREQ=")
        {
            return invalid("la repetición debe incluir FREQ=");
        }
        Ok(())
    }
}

/// Una aparición de un evento en la agenda (los que se repiten aparecen varias veces).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occurrence {
    pub event: Event,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

/// Cuenta CalDAV/CardDAV (Nextcloud, Radicale, iCloud, Fastmail...). La contraseña
/// vive en el llavero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DavAccount {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub username: String,
    /// Última sincronización correcta (RFC 3339).
    #[serde(default)]
    pub last_sync: Option<String>,
    /// Cuenta de correo OAuth cuyo token se usa (Google); sin ella, contraseña.
    #[serde(default)]
    pub mail_account_id: Option<i64>,
}

/// Libreta de direcciones. Sin `account_id` es local.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressBook {
    pub id: i64,
    pub name: String,
    /// Cuenta CardDAV con la que se sincroniza, si la hay.
    #[serde(default)]
    pub dav_account_id: Option<i64>,
    #[serde(default)]
    pub account_id: Option<i64>,
    #[serde(default)]
    pub remote_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    pub id: i64,
    #[serde(flatten)]
    pub contact: NewContact,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewContact {
    pub address_book_id: i64,
    /// UID de vCard; si se deja vacío se genera.
    #[serde(default)]
    pub uid: String,
    pub full_name: String,
    #[serde(default)]
    pub emails: Vec<String>,
    #[serde(default)]
    pub phones: Vec<String>,
    #[serde(default)]
    pub organization: String,
    #[serde(default)]
    pub notes: String,
}

impl NewContact {
    pub fn validate(&self) -> crate::Result<()> {
        if self.full_name.trim().is_empty() && self.emails.iter().all(|e| e.trim().is_empty()) {
            return Err(crate::Error::Invalid("el contacto necesita nombre o email".into()));
        }
        if let Some(e) = self.emails.iter().find(|e| !e.trim().is_empty() && !e.contains('@')) {
            return Err(crate::Error::Invalid(format!("email no válido: {e}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn ev() -> NewEvent {
        NewEvent {
            calendar_id: 1,
            uid: String::new(),
            summary: "Reunión".into(),
            description: String::new(),
            location: String::new(),
            start: Utc.with_ymd_and_hms(2026, 12, 18, 9, 0, 0).unwrap(),
            end: Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap(),
            all_day: false,
            rrule: None,
        }
    }

    #[test]
    fn event_validation() {
        assert!(ev().validate().is_ok());
        assert!(NewEvent { summary: " ".into(), ..ev() }.validate().is_err());
        let e = ev();
        assert!(NewEvent { end: e.start - chrono::Duration::hours(1), ..e }.validate().is_err());
        assert!(NewEvent { rrule: Some("FREQ=WEEKLY;BYDAY=MO".into()), ..ev() }.validate().is_ok());
        assert!(
            NewEvent { rrule: Some("INTERVAL=2;FREQ=DAILY".into()), ..ev() }.validate().is_ok()
        );
        assert!(NewEvent { rrule: Some("cada lunes".into()), ..ev() }.validate().is_err());
    }

    #[test]
    fn contact_validation() {
        let c = NewContact { address_book_id: 1, full_name: "Pepe".into(), ..Default::default() };
        assert!(c.validate().is_ok());
        let only_mail =
            NewContact { full_name: "".into(), emails: vec!["p@x.es".into()], ..c.clone() };
        assert!(only_mail.validate().is_ok());
        assert!(NewContact { full_name: "".into(), ..c.clone() }.validate().is_err());
        assert!(NewContact { emails: vec!["pepe".into()], ..c }.validate().is_err());
    }
}
