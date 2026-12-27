// SPDX-License-Identifier: GPL-3.0-or-later
//! Notices before each event of the calendar.

use crate::notices::Notice;
use crate::{Result, Service};
use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone, Utc};
use rustlook_core::{NotificationAction, NotificationKind, NotificationSource, Occurrence};

/// An event that ends as soon as it starts still gets its notice within this time.
const GRACE_MINUTES: i64 = 5;
/// Shown notices are remembered this long: more than any event that may still be going on.
const KEEP_DAYS: i64 = 400;

/// Real instant of an all-day date (they are stored at 00:00 UTC): 00:00 local time.
fn instant(d: DateTime<Utc>, all_day: bool) -> DateTime<Utc> {
    if !all_day {
        return d;
    }
    let midnight = d.date_naive().and_time(NaiveTime::MIN);
    Local.from_local_datetime(&midnight).earliest().map(|t| t.to_utc()).unwrap_or(d)
}

impl Service {
    /// Notices to show at `now`, marked as shown so that each one is returned only once. One
    /// that was missed (Rustlook closed, computer asleep) is returned while its event has not
    /// ended. The notification rules may leave some out, or ask for them with the notices off.
    pub fn take_due_reminders(&self, now: DateTime<Utc>) -> Result<Vec<Notice<Occurrence>>> {
        let conf = self.settings().calendar;
        let rules = self.active_notification_rules(NotificationKind::Event)?;
        if !conf.reminders && rules.is_empty() {
            return Ok(Vec::new());
        }
        let longest = self.store().longest_reminder()?.max(conf.reminder_minutes as i32);
        // A day of margin on both sides: all-day events are stored in UTC.
        let day = Duration::days(1);
        let from = now - day;
        let to = now + Duration::minutes(longest.into()) + day;
        let mut due = Vec::new();
        for o in self.agenda(from, to, None)? {
            let e = &o.event.event;
            let Some(minutes) = e.reminder.minutes(e.all_day, &conf) else { continue };
            let start = instant(o.start, e.all_day);
            let end = instant(o.end, e.all_day);
            let source = NotificationSource {
                kind: NotificationKind::Event,
                calendar_id: Some(e.calendar_id),
                ..Default::default()
            };
            let action = rustlook_core::notification_action(&rules, &source, conf.reminders);
            if action == NotificationAction::Mute {
                continue;
            }
            let at = start - Duration::minutes(minutes.into());
            let last = end.max(start.max(at) + Duration::minutes(GRACE_MINUTES));
            if at <= now
                && now < last
                && self.store().mark_reminder_shown(o.event.id, o.start, at)?
            {
                if let Err(e) = self.store().emit_reminder_webhook(o.event.id, o.start, o.end) {
                    tracing::warn!(error = %e, "webhooks: event.reminder");
                }
                due.push(Notice { item: o, urgent: action == NotificationAction::Urgent });
            }
        }
        Ok(due)
    }

    /// Forgets notices shown long ago.
    pub fn purge_shown_reminders(&self) -> Result<usize> {
        Ok(self.store().purge_shown_reminders(Utc::now() - Duration::days(KEEP_DAYS))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlook_core::{NewEvent, Reminder};

    fn service() -> Service {
        Service::in_memory(std::sync::Arc::new(rustlook_secrets::MemorySecrets::default())).unwrap()
    }

    fn event(svc: &Service, start: DateTime<Utc>, reminder: Reminder) -> NewEvent {
        NewEvent {
            calendar_id: svc.store().calendars().unwrap()[0].id,
            uid: String::new(),
            summary: "Reunión".into(),
            description: String::new(),
            location: String::new(),
            start,
            end: start + Duration::hours(1),
            all_day: false,
            rrule: None,
            reminder,
        }
    }

    fn add(svc: &Service, start: DateTime<Utc>, reminder: Reminder) {
        let e = event(svc, start, reminder);
        svc.store().add_event(&e).unwrap();
    }

    fn count(svc: &Service, now: DateTime<Utc>) -> usize {
        svc.take_due_reminders(now).unwrap().len()
    }

    fn at(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 18, h, m, 0).unwrap()
    }

    #[test]
    fn once_and_on_time() {
        let svc = service();
        let e = event(&svc, at(10, 0), Reminder::Default);
        let id = svc.store().add_event(&e).unwrap().id;
        assert_eq!(count(&svc, at(9, 44)), 0);
        assert_eq!(count(&svc, at(9, 45)), 1);
        assert_eq!(count(&svc, at(9, 46)), 0);
        // Moving the event, or its notice, notifies again.
        let moved = NewEvent { start: at(12, 0), end: at(13, 0), ..e.clone() };
        svc.store().update_event(id, &moved).unwrap();
        assert_eq!(count(&svc, at(11, 44)), 0);
        assert_eq!(count(&svc, at(11, 45)), 1);
        let later = NewEvent { reminder: Reminder::Minutes(5), ..moved };
        svc.store().update_event(id, &later).unwrap();
        assert_eq!(count(&svc, at(11, 50)), 0);
        assert_eq!(count(&svc, at(11, 55)), 1);
    }

    #[test]
    fn missed_ones_until_the_event_ends() {
        let svc = service();
        add(&svc, at(10, 0), Reminder::Default);
        assert_eq!(count(&svc, at(11, 0)), 0);
        assert_eq!(count(&svc, at(10, 30)), 1);
        // Without duration and with the notice at the start.
        let e = event(&svc, at(15, 0), Reminder::Minutes(0));
        svc.store().add_event(&NewEvent { end: e.start, ..e }).unwrap();
        assert_eq!(count(&svc, at(15, 1)), 1);
    }

    #[test]
    fn settings_and_long_notices() {
        let svc = service();
        add(&svc, at(10, 0), Reminder::None);
        add(&svc, at(10, 0), Reminder::Default);
        add(&svc, at(10, 0), Reminder::Minutes(7 * 24 * 60));
        let mut c = svc.settings();
        c.calendar.reminders = false;
        svc.set_settings(&c);
        assert_eq!(count(&svc, at(9, 50)), 0);
        c.calendar.reminders = true;
        c.calendar.default_reminder = false;
        svc.set_settings(&c);
        assert_eq!(count(&svc, at(10, 0) - Duration::days(7) - Duration::minutes(1)), 0);
        assert_eq!(count(&svc, at(10, 0) - Duration::days(7)), 1);
        assert_eq!(count(&svc, at(9, 50)), 0);
        c.calendar.default_reminder = true;
        svc.set_settings(&c);
        assert_eq!(count(&svc, at(9, 50)), 1);
    }

    #[test]
    fn rules_by_calendar() {
        use rustlook_core::{NewCalendar, NewNotificationRule};
        let svc = service();
        let work = NewCalendar { name: "Trabajo".into(), ..Default::default() };
        let work = svc.store().add_calendar(&work).unwrap().id;
        add(&svc, at(10, 0), Reminder::Default);
        let e = event(&svc, at(10, 0), Reminder::Default);
        svc.store().add_event(&NewEvent { calendar_id: work, ..e }).unwrap();
        let rule = |action| NewNotificationRule {
            kind: NotificationKind::Event,
            calendar_id: Some(work),
            action,
            ..Default::default()
        };
        // With the notices off, only those of that calendar.
        let mut c = svc.settings();
        c.calendar.reminders = false;
        svc.set_settings(&c);
        let id = svc.store().add_notification_rule(&rule(NotificationAction::Urgent)).unwrap().id;
        let due = svc.take_due_reminders(at(9, 50)).unwrap();
        assert_eq!(due.len(), 1);
        assert!(due[0].urgent && due[0].item.event.event.calendar_id == work);
        // And the other way round.
        svc.store().delete_notification_rule(id).unwrap();
        svc.store().add_notification_rule(&rule(NotificationAction::Mute)).unwrap();
        let e = event(&svc, at(12, 0), Reminder::Default);
        svc.store().add_event(&NewEvent { calendar_id: work, ..e }).unwrap();
        add(&svc, at(12, 0), Reminder::Default);
        c.calendar.reminders = true;
        svc.set_settings(&c);
        let due = svc.take_due_reminders(at(11, 50)).unwrap();
        assert_eq!(due.len(), 1);
        assert!(!due[0].urgent && due[0].item.event.event.calendar_id != work);
    }

    #[test]
    fn each_occurrence_and_all_day() {
        let svc = service();
        let e = event(&svc, at(10, 0), Reminder::Default);
        svc.store().add_event(&NewEvent { rrule: Some("FREQ=DAILY".into()), ..e }).unwrap();
        for d in 0..3 {
            let now = at(9, 50) + Duration::days(d);
            assert_eq!((count(&svc, now), count(&svc, now)), (1, 0));
        }
        let svc = service();
        let e = event(&svc, at(0, 0), Reminder::Default);
        let e = NewEvent { all_day: true, end: at(0, 0) + Duration::days(1), ..e };
        svc.store().add_event(&e).unwrap();
        let nine = Local.with_ymd_and_hms(2026, 12, 18, 9, 0, 0).unwrap().to_utc();
        assert_eq!(count(&svc, nine - Duration::minutes(1)), 0);
        assert_eq!(count(&svc, nine), 1);
    }
}
