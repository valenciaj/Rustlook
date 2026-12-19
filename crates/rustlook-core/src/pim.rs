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
    /// Admite eventos (VEVENT).
    #[serde(default = "yes")]
    pub events: bool,
    /// Admite tareas (VTODO). Google y Microsoft no las guardan en el calendario.
    #[serde(default = "yes")]
    pub tasks: bool,
}

fn yes() -> bool {
    true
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

/// Estado de una tarea (STATUS de un VTODO).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    NeedsAction,
    InProcess,
    Completed,
    Cancelled,
}

impl TaskStatus {
    /// Valor de iCalendar (`NEEDS-ACTION`, `IN-PROCESS`...).
    pub fn as_ical(self) -> &'static str {
        match self {
            Self::NeedsAction => "NEEDS-ACTION",
            Self::InProcess => "IN-PROCESS",
            Self::Completed => "COMPLETED",
            Self::Cancelled => "CANCELLED",
        }
    }

    pub fn from_ical(s: &str) -> Self {
        match s.trim().to_ascii_uppercase().as_str() {
            "IN-PROCESS" => Self::InProcess,
            "COMPLETED" => Self::Completed,
            "CANCELLED" => Self::Cancelled,
            _ => Self::NeedsAction,
        }
    }

    /// Ni hecha ni cancelada.
    pub fn is_open(self) -> bool {
        matches!(self, Self::NeedsAction | Self::InProcess)
    }
}

/// Tarea pendiente (VTODO). Vive en un calendario, como en CalDAV.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: i64,
    #[serde(flatten)]
    pub task: NewTask,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTask {
    pub calendar_id: i64,
    /// UID de iCalendar; si se deja vacío se genera.
    #[serde(default)]
    pub uid: String,
    pub summary: String,
    #[serde(default)]
    pub description: String,
    /// Fecha límite en UTC. Con `all_day`, solo cuenta el día (00:00 UTC).
    #[serde(default)]
    pub due: Option<DateTime<Utc>>,
    #[serde(default)]
    pub all_day: bool,
    /// Prioridad de iCalendar: 0 sin prioridad, 1 la más alta, 9 la más baja.
    #[serde(default)]
    pub priority: u8,
    #[serde(default)]
    pub status: TaskStatus,
    /// Porcentaje hecho (0-100).
    #[serde(default)]
    pub percent: u8,
    /// Cuándo se terminó (lo pone Rustlook al marcarla como hecha si falta).
    #[serde(default)]
    pub completed: Option<DateTime<Utc>>,
}

impl NewTask {
    pub fn validate(&self) -> crate::Result<()> {
        let invalid = |m: &str| Err(crate::Error::Invalid(m.into()));
        if self.summary.trim().is_empty() {
            return invalid("la tarea necesita un título");
        }
        if self.priority > 9 {
            return invalid("la prioridad va de 0 a 9");
        }
        if self.percent > 100 {
            return invalid("el porcentaje va de 0 a 100");
        }
        Ok(())
    }

    /// Ajusta los campos que dependen del estado: hecha → 100 % y fecha de fin;
    /// abierta → sin fecha de fin.
    pub fn normalized(mut self, now: DateTime<Utc>) -> Self {
        if self.status == TaskStatus::Completed {
            self.percent = 100;
            self.completed.get_or_insert(now);
        } else {
            self.completed = None;
            if self.percent == 100 && self.status.is_open() {
                self.percent = 99;
            }
        }
        self
    }

    /// Vencida en `now` (abierta y con la fecha límite pasada). Las de día completo
    /// vencen al acabar su día.
    pub fn overdue(&self, now: DateTime<Utc>) -> bool {
        let Some(due) = self.due else { return false };
        let limit = if self.all_day { due + chrono::Duration::days(1) } else { due };
        self.status.is_open() && limit <= now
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

    #[test]
    fn task_rules() {
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 12, 0, 0).unwrap();
        let t = NewTask { calendar_id: 1, summary: "Comprar pan".into(), ..Default::default() };
        assert!(t.validate().is_ok());
        assert!(NewTask { summary: " ".into(), ..t.clone() }.validate().is_err());
        assert!(NewTask { priority: 10, ..t.clone() }.validate().is_err());

        let done = NewTask { status: TaskStatus::Completed, ..t.clone() }.normalized(now);
        assert_eq!((done.percent, done.completed), (100, Some(now)));
        let reopened = NewTask { status: TaskStatus::NeedsAction, ..done }.normalized(now);
        assert_eq!((reopened.percent, reopened.completed), (99, None));

        let today = Utc.with_ymd_and_hms(2026, 12, 19, 0, 0, 0).unwrap();
        let day = NewTask { due: Some(today), all_day: true, ..t.clone() };
        assert!(!day.overdue(now));
        assert!(day.overdue(now + chrono::Duration::days(1)));
        assert!(NewTask { due: Some(now), ..t.clone() }.overdue(now));
        assert!(!NewTask { due: Some(now), status: TaskStatus::Cancelled, ..t }.overdue(now));
        assert_eq!(TaskStatus::from_ical("in-process"), TaskStatus::InProcess);
        assert_eq!(TaskStatus::from_ical("raro"), TaskStatus::NeedsAction);
    }
}
