// SPDX-License-Identifier: GPL-3.0-or-later
//! Enviar más tarde y recordatorios de seguimiento.

use crate::{Address, OutgoingMessage};
use chrono::{DateTime, Datelike, Duration, Local, NaiveTime, TimeZone, Utc, Weekday};
use serde::{Deserialize, Serialize};

/// Estado de un envío programado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleStatus {
    /// Espera su hora (o el siguiente reintento).
    Pending,
    /// Enviándose ahora mismo.
    Sending,
    /// Se agotaron los reintentos o se cortó a medio enviar: hay que revisarlo.
    Failed,
}

impl ScheduleStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Sending => "sending",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pending" => Self::Pending,
            "sending" => Self::Sending,
            "failed" => Self::Failed,
            _ => return None,
        })
    }
}

/// Mensaje que se enviará más tarde.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledMessage {
    pub id: i64,
    pub account_id: i64,
    /// Cuándo se envía (o se reintenta).
    pub send_at: DateTime<Utc>,
    pub message: OutgoingMessage,
    /// Días para recordar si nadie contesta (tras enviarlo).
    pub follow_up_days: Option<u32>,
    pub status: ScheduleStatus,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Petición para programar un envío.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewScheduled {
    pub send_at: DateTime<Utc>,
    pub message: OutgoingMessage,
    #[serde(default)]
    pub follow_up_days: Option<u32>,
}

/// Estado de un seguimiento.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FollowUpStatus {
    /// Aún no vence y nadie ha contestado.
    Waiting,
    /// Venció sin respuesta: toca escribir otra vez.
    Due,
    /// Llegó una respuesta.
    Replied,
    /// Lo quitó el usuario.
    Dismissed,
}

/// Recordatorio de un mensaje enviado que espera respuesta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUp {
    pub id: i64,
    pub account_id: i64,
    /// Message-ID del mensaje enviado, con `<>`.
    pub message_id: String,
    pub subject: String,
    pub recipients: Vec<Address>,
    pub sent_at: DateTime<Utc>,
    pub due_at: DateTime<Utc>,
    pub status: FollowUpStatus,
    /// Cuándo llegó la respuesta, si llegó.
    pub replied_at: Option<DateTime<Utc>>,
}

/// Validación común de los días de seguimiento.
pub fn check_follow_up_days(days: Option<u32>) -> crate::Result<()> {
    match days {
        Some(0) => Err(crate::Error::Invalid("los días de seguimiento deben ser 1 o más".into())),
        Some(d) if d > 365 => {
            Err(crate::Error::Invalid("como mucho 365 días de seguimiento".into()))
        }
        _ => Ok(()),
    }
}

/// Atajos de «Enviar más tarde», calculados en hora local.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendLaterPreset {
    /// Dentro de una hora.
    InOneHour,
    /// Esta tarde (a las `afternoon_hour`), o mañana a esa hora si ya pasó.
    ThisAfternoon,
    /// Mañana a las `morning_hour`.
    TomorrowMorning,
    /// El lunes que viene a las `morning_hour`.
    NextMonday,
}

impl SendLaterPreset {
    pub const ALL: [Self; 4] =
        [Self::InOneHour, Self::ThisAfternoon, Self::TomorrowMorning, Self::NextMonday];

    pub fn label(self) -> &'static str {
        match self {
            Self::InOneHour => "Dentro de una hora",
            Self::ThisAfternoon => "Esta tarde",
            Self::TomorrowMorning => "Mañana por la mañana",
            Self::NextMonday => "El lunes por la mañana",
        }
    }

    /// Momento del atajo visto desde `now`.
    pub fn resolve<Tz: TimeZone>(
        self,
        now: DateTime<Tz>,
        morning_hour: u32,
        afternoon_hour: u32,
    ) -> DateTime<Utc> {
        let tz = now.timezone();
        let at = |days: i64, hour: u32| {
            let date = now.date_naive() + Duration::days(days);
            let naive = date.and_time(NaiveTime::from_hms_opt(hour.min(23), 0, 0).unwrap());
            // Cambio de hora: si esa hora no existe, la siguiente válida.
            tz.from_local_datetime(&naive)
                .earliest()
                .or_else(|| tz.from_local_datetime(&(naive + Duration::hours(1))).earliest())
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|| naive.and_utc())
        };
        match self {
            Self::InOneHour => (now + Duration::hours(1)).with_timezone(&Utc),
            Self::ThisAfternoon => {
                let today = at(0, afternoon_hour);
                if today > now.with_timezone(&Utc) { today } else { at(1, afternoon_hour) }
            }
            Self::TomorrowMorning => at(1, morning_hour),
            Self::NextMonday => {
                let ahead = match now.weekday() {
                    Weekday::Mon => 7,
                    d => 7 - i64::from(d.num_days_from_monday()),
                };
                at(ahead, morning_hour)
            }
        }
    }

    /// Igual que [`resolve`](Self::resolve) con la hora local del equipo.
    pub fn resolve_local(self, morning_hour: u32, afternoon_hour: u32) -> DateTime<Utc> {
        self.resolve(Local::now(), morning_hour, afternoon_hour)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn madrid(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<FixedOffset> {
        FixedOffset::east_opt(3600).unwrap().with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    #[test]
    fn presets() {
        // Viernes 18 de diciembre de 2026, 10:30 en Madrid (UTC+1).
        let now = madrid(2026, 12, 18, 10, 30);
        let utc = |d: DateTime<FixedOffset>| d.with_timezone(&Utc);
        assert_eq!(
            SendLaterPreset::InOneHour.resolve(now, 8, 16),
            utc(madrid(2026, 12, 18, 11, 30))
        );
        assert_eq!(
            SendLaterPreset::ThisAfternoon.resolve(now, 8, 16),
            utc(madrid(2026, 12, 18, 16, 0))
        );
        assert_eq!(
            SendLaterPreset::TomorrowMorning.resolve(now, 8, 16),
            utc(madrid(2026, 12, 19, 8, 0))
        );
        assert_eq!(
            SendLaterPreset::NextMonday.resolve(now, 9, 16),
            utc(madrid(2026, 12, 21, 9, 0))
        );
        // Por la tarde, «esta tarde» pasa a mañana; un lunes, «el lunes» es el siguiente.
        let late = madrid(2026, 12, 21, 17, 0);
        assert_eq!(
            SendLaterPreset::ThisAfternoon.resolve(late, 8, 16),
            utc(madrid(2026, 12, 22, 16, 0))
        );
        assert_eq!(
            SendLaterPreset::NextMonday.resolve(late, 8, 16),
            utc(madrid(2026, 12, 28, 8, 0))
        );
    }

    #[test]
    fn status_roundtrip_and_days() {
        for s in [ScheduleStatus::Pending, ScheduleStatus::Sending, ScheduleStatus::Failed] {
            assert_eq!(ScheduleStatus::parse(s.as_str()), Some(s));
        }
        assert!(check_follow_up_days(None).is_ok());
        assert!(check_follow_up_days(Some(3)).is_ok());
        assert!(check_follow_up_days(Some(0)).is_err());
        assert!(check_follow_up_days(Some(400)).is_err());
    }
}
