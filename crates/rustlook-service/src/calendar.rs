// SPDX-License-Identifier: GPL-3.0-or-later
//! Agenda: events in an interval with recurrences (RRULE) already expanded.

use crate::{Result, Service};
use chrono::{DateTime, Utc};
use rustlook_core::{Event, Occurrence};

/// At most this many occurrences per recurring event and query.
const MAX_OCCURRENCES: u16 = 1000;

/// System time zone (IANA), so that "every Monday at 18:00" stays at 18:00 in summer and
/// winter. UTC if unknown.
pub fn local_tz() -> String {
    iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".into())
}

/// Occurrences of `event` that overlap `[from, to)`, recurring in the `tz` zone.
pub fn expand(event: &Event, from: DateTime<Utc>, to: DateTime<Utc>, tz: &str) -> Vec<Occurrence> {
    let e = &event.event;
    let duration = e.end - e.start;
    let overlaps = |s: DateTime<Utc>| {
        let end = s + duration;
        s < to && (end > from || (duration.is_zero() && s >= from))
    };
    let one = |start| Occurrence { event: event.clone(), start, end: start + duration };
    let Some(rule) = e.rrule.as_deref() else {
        return if overlaps(e.start) { vec![one(e.start)] } else { vec![] };
    };
    // All-day ones recur in UTC (they are dates, without a time).
    let tz: rrule::Tz = if e.all_day {
        rrule::Tz::UTC
    } else {
        tz.parse::<chrono_tz::Tz>().map(rrule::Tz::Tz).unwrap_or(rrule::Tz::UTC)
    };
    let local = e.start.with_timezone(&tz);
    let dtstart = match tz {
        rrule::Tz::Tz(t) if t != chrono_tz::UTC => {
            format!("DTSTART;TZID={}:{}", t.name(), local.format("%Y%m%dT%H%M%S"))
        }
        _ => format!("DTSTART:{}", e.start.format("%Y%m%dT%H%M%SZ")),
    };
    let rule = rule.trim().trim_start_matches("RRULE:");
    let set: rrule::RRuleSet = match format!("{dtstart}\nRRULE:{rule}").parse() {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!(event = event.id, error = %err, "invalid RRULE; shown once");
            return if overlaps(e.start) { vec![one(e.start)] } else { vec![] };
        }
    };
    let after = (from - duration - chrono::Duration::seconds(1)).with_timezone(&tz);
    let before = to.with_timezone(&tz);
    set.after(after)
        .before(before)
        .all(MAX_OCCURRENCES)
        .dates
        .into_iter()
        .map(|d| d.with_timezone(&Utc))
        .filter(|s| overlaps(*s))
        .map(one)
        .collect()
}

impl Service {
    /// Agenda of `[from, to)`, sorted by start time.
    pub fn agenda(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        calendar_id: Option<i64>,
    ) -> Result<Vec<Occurrence>> {
        let events = self.store().events_between(from, to, calendar_id)?;
        let tz = local_tz();
        let mut out: Vec<_> = events.iter().flat_map(|e| expand(e, from, to, &tz)).collect();
        out.sort_by_key(|o| (o.start, o.event.id));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use rustlook_core::NewEvent;

    fn event(start: DateTime<Utc>, hours: i64, rrule: Option<&str>) -> Event {
        Event {
            id: 1,
            event: NewEvent {
                calendar_id: 1,
                uid: "u".into(),
                summary: "Yoga".into(),
                description: String::new(),
                location: String::new(),
                start,
                end: start + chrono::Duration::hours(hours),
                all_day: false,
                rrule: rrule.map(Into::into),
                reminder: Default::default(),
            },
        }
    }

    fn utc(y: i32, m: u32, d: u32, h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap()
    }

    #[test]
    fn single_event() {
        let e = event(utc(2026, 12, 18, 9), 1, None);
        assert_eq!(expand(&e, utc(2026, 12, 18, 0), utc(2026, 12, 19, 0), "UTC").len(), 1);
        assert!(expand(&e, utc(2026, 12, 18, 10), utc(2026, 12, 19, 0), "UTC").is_empty());
    }

    #[test]
    fn weekly_keeps_local_hour_across_dst() {
        // Monday 16 March 2026 at 18:00 in Madrid (17:00 UTC, winter).
        let e = event(utc(2026, 3, 16, 17), 1, Some("FREQ=WEEKLY;COUNT=3"));
        let occ = expand(&e, utc(2026, 3, 1, 0), utc(2026, 4, 30, 0), "Europe/Madrid");
        let starts: Vec<_> = occ.iter().map(|o| o.start).collect();
        // The clocks change on 29 March: the 30th is still at 18:00 local (16:00 UTC).
        assert_eq!(starts, vec![utc(2026, 3, 16, 17), utc(2026, 3, 23, 17), utc(2026, 3, 30, 16)]);
        assert_eq!(occ[2].end, utc(2026, 3, 30, 17));
    }

    #[test]
    fn range_cuts_and_overlap() {
        let e = event(utc(2026, 12, 1, 23), 2, Some("FREQ=DAILY"));
        // From noon on the 10th to the 12th: the one on the 9th (ends on the 10th at 1:00) is out,
        // those on the 10th and 11th are in.
        let occ = expand(
            &e,
            utc(2026, 12, 10, 0) + chrono::Duration::hours(2),
            utc(2026, 12, 12, 0),
            "UTC",
        );
        let starts: Vec<_> = occ.iter().map(|o| o.start).collect();
        assert_eq!(starts, vec![utc(2026, 12, 10, 23), utc(2026, 12, 11, 23)]);
        // One that started before the range and is still going does count.
        let occ = expand(&e, utc(2026, 12, 11, 0), utc(2026, 12, 11, 1), "UTC");
        assert_eq!(occ.len(), 1);
        assert_eq!(occ[0].start, utc(2026, 12, 10, 23));
    }

    #[test]
    fn bad_rule_shows_once() {
        let e = event(utc(2026, 12, 18, 9), 1, Some("FREQ=NUNCA"));
        assert_eq!(expand(&e, utc(2026, 12, 1, 0), utc(2026, 12, 31, 0), "UTC").len(), 1);
    }
}
