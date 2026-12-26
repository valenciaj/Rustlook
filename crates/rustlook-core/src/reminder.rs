// SPDX-License-Identifier: GPL-3.0-or-later
//! When to notify before an event.

use crate::config::CalendarConfig;
use serde::{Deserialize, Serialize};

/// Furthest notice accepted, before or after the start: four weeks.
pub const MAX_REMINDER_MINUTES: i32 = 28 * 24 * 60;

/// Notice of an event. In JSON: `"default"`, `"none"` or `{"minutes": 15}`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reminder {
    /// Whatever Preferences says.
    #[default]
    Default,
    None,
    /// Minutes before the start; negative, after it (e.g. an all-day event at 9:00: -540). An
    /// all-day event starts at 00:00 local time.
    Minutes(i32),
}

impl Reminder {
    /// Minutes before the start, or `None` if there is nothing to notify.
    pub fn minutes(self, all_day: bool, c: &CalendarConfig) -> Option<i32> {
        match self {
            Self::None => None,
            Self::Minutes(m) => Some(m),
            Self::Default if !c.default_reminder => None,
            Self::Default if all_day => Some(-(c.all_day_reminder_hour as i32) * 60),
            Self::Default => Some(c.reminder_minutes as i32),
        }
    }

    pub fn is_valid(self) -> bool {
        !matches!(self, Self::Minutes(m) if m.unsigned_abs() > MAX_REMINDER_MINUTES as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_and_defaults() {
        for (r, json) in [
            (Reminder::Default, "\"default\""),
            (Reminder::None, "\"none\""),
            (Reminder::Minutes(15), "{\"minutes\":15}"),
        ] {
            assert_eq!(serde_json::to_string(&r).unwrap(), json);
            assert_eq!(serde_json::from_str::<Reminder>(json).unwrap(), r);
        }
        let mut c = CalendarConfig::default();
        assert_eq!(Reminder::Default.minutes(false, &c), Some(15));
        assert_eq!(Reminder::Default.minutes(true, &c), Some(-540));
        assert_eq!(Reminder::None.minutes(false, &c), None);
        c.default_reminder = false;
        assert_eq!(Reminder::Default.minutes(false, &c), None);
        assert_eq!(Reminder::Minutes(5).minutes(false, &c), Some(5));
        assert!(!Reminder::Minutes(i32::MIN).is_valid());
    }
}
