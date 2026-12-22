// SPDX-License-Identifier: GPL-3.0-or-later
//! Send later and follow-up reminders.

use crate::{Address, OutgoingMessage};
use chrono::{DateTime, Datelike, Duration, Local, NaiveTime, TimeZone, Utc, Weekday};
use rustlook_i18n::tr;
use serde::{Deserialize, Serialize};

/// Status of a scheduled message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleStatus {
    /// Waiting for its time (or for the next retry).
    Pending,
    /// Being sent right now.
    Sending,
    /// Ran out of retries or was interrupted while sending: it needs a look.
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

/// Message that will be sent later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledMessage {
    pub id: i64,
    pub account_id: i64,
    /// When it is sent (or retried).
    pub send_at: DateTime<Utc>,
    pub message: OutgoingMessage,
    /// Days after which to remind if nobody replies (once sent).
    pub follow_up_days: Option<u32>,
    pub status: ScheduleStatus,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Request to schedule a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewScheduled {
    pub send_at: DateTime<Utc>,
    pub message: OutgoingMessage,
    #[serde(default)]
    pub follow_up_days: Option<u32>,
}

/// Status of a follow-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FollowUpStatus {
    /// Not due yet and nobody has replied.
    Waiting,
    /// Fell due without a reply: time to write again.
    Due,
    /// A reply arrived.
    Replied,
    /// Dismissed by the user.
    Dismissed,
}

/// Reminder for a sent message that expects a reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowUp {
    pub id: i64,
    pub account_id: i64,
    /// Message-ID of the sent message, with `<>`.
    pub message_id: String,
    pub subject: String,
    pub recipients: Vec<Address>,
    pub sent_at: DateTime<Utc>,
    pub due_at: DateTime<Utc>,
    pub status: FollowUpStatus,
    /// When the reply arrived, if it did.
    pub replied_at: Option<DateTime<Utc>>,
}

/// Common validation of the follow-up days.
pub fn check_follow_up_days(days: Option<u32>) -> crate::Result<()> {
    match days {
        Some(0) => Err(crate::Error::Invalid(tr("the follow-up days must be 1 or more").into())),
        Some(d) if d > 365 => Err(crate::Error::Invalid(tr("at most 365 follow-up days").into())),
        _ => Ok(()),
    }
}

/// "Send later" shortcuts, computed in local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendLaterPreset {
    /// In one hour.
    InOneHour,
    /// This afternoon (at `afternoon_hour`), or tomorrow at that time if it has passed.
    ThisAfternoon,
    /// Tomorrow at `morning_hour`.
    TomorrowMorning,
    /// Next Monday at `morning_hour`.
    NextMonday,
}

impl SendLaterPreset {
    pub const ALL: [Self; 4] =
        [Self::InOneHour, Self::ThisAfternoon, Self::TomorrowMorning, Self::NextMonday];

    pub fn label(self) -> &'static str {
        match self {
            Self::InOneHour => tr("In one hour"),
            Self::ThisAfternoon => tr("This afternoon"),
            Self::TomorrowMorning => tr("Tomorrow morning"),
            Self::NextMonday => tr("Monday morning"),
        }
    }

    /// Moment of the shortcut as seen from `now`.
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
            // Clock change: if that time does not exist, the next valid one.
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

    /// Same as [`resolve`](Self::resolve) with the computer's local time.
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
        // Friday 18 December 2026, 10:30 in Madrid (UTC+1).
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
        // In the evening, "this afternoon" becomes tomorrow; on a Monday, "Monday" is the next one.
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
