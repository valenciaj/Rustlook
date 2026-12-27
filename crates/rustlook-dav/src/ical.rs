// SPDX-License-Identifier: GPL-3.0-or-later
//! iCalendar events (RFC 5545): what Rustlook stores of a VEVENT.

use crate::text::{Property, escape, fold, parse_line, split_escaped, unescape, unfold};
use chrono::{DateTime, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use rustlook_core::{MAX_REMINDER_MINUTES, Reminder, TaskStatus};

/// Data of a VEVENT. Times in UTC; all-day ones at 00:00 UTC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IcalEvent {
    pub uid: String,
    pub summary: String,
    pub description: String,
    pub location: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub all_day: bool,
    pub rrule: Option<String>,
    /// From its VALARM; without one, the default.
    pub reminder: Reminder,
}

pub(crate) fn parse_naive(v: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok()
}

/// Date or time of DTSTART/DTEND. Returns (instant, is it a date without time?).
pub(crate) fn parse_time(p: &Property) -> Option<(DateTime<Utc>, bool)> {
    let v = p.value.trim();
    if p.param("VALUE").is_some_and(|x| x.eq_ignore_ascii_case("DATE")) || v.len() == 8 {
        let d = NaiveDate::parse_from_str(v, "%Y%m%d").ok()?;
        return Some((d.and_hms_opt(0, 0, 0)?.and_utc(), true));
    }
    if let Some(utc) = v.strip_suffix('Z') {
        return Some((parse_naive(utc)?.and_utc(), false));
    }
    let naive = parse_naive(v)?;
    let t = match p.param("TZID").and_then(|tz| tz.parse::<chrono_tz::Tz>().ok()) {
        Some(tz) => tz.from_local_datetime(&naive).earliest()?.to_utc(),
        // "Floating" time or unknown zone: the computer's.
        None => Local.from_local_datetime(&naive).earliest()?.to_utc(),
    };
    Some((t, false))
}

/// iCalendar ISO 8601 duration (`PT1H30M`, `P1D`, `-PT15M`...).
pub(crate) fn parse_duration(v: &str) -> Option<Duration> {
    let (neg, v) = match v.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, v.strip_prefix('+').unwrap_or(v)),
    };
    let v = v.strip_prefix('P')?;
    let (mut total, mut num, mut in_time) = (Duration::zero(), String::new(), false);
    for c in v.chars() {
        match c {
            'T' => in_time = true,
            '0'..='9' => num.push(c),
            _ => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                total += match (c, in_time) {
                    ('W', _) => Duration::weeks(n),
                    ('D', _) => Duration::days(n),
                    ('H', true) => Duration::hours(n),
                    ('M', true) => Duration::minutes(n),
                    ('S', true) => Duration::seconds(n),
                    _ => return None,
                };
            }
        }
    }
    Some(if neg { -total } else { total })
}

/// Properties of the main `name` component (VEVENT, VTODO) of an iCalendar object: not the
/// exceptions with RECURRENCE-ID nor the VALARMs inside.
fn component(ics: &str, name: &str) -> Option<Vec<Property>> {
    let mut inside = false;
    let mut nested = 0;
    let mut props: Vec<Property> = Vec::new();
    for line in unfold(ics) {
        let Some(p) = parse_line(&line) else { continue };
        let value = p.value.trim().to_ascii_uppercase();
        match p.name.as_str() {
            "BEGIN" if !inside && value == name => {
                inside = true;
                props.clear();
            }
            "BEGIN" if inside => nested += 1, // VALARM...
            "END" if inside && nested == 0 && value == name => {
                if props.iter().any(|p| p.name == "RECURRENCE-ID") {
                    inside = false;
                    continue;
                }
                return Some(props);
            }
            "END" if inside && nested > 0 => nested -= 1,
            _ if inside && nested == 0 => props.push(p),
            _ => {}
        }
    }
    None
}

/// Reads the main VEVENT of an iCalendar object (not the exceptions with RECURRENCE-ID).
pub fn parse_event(ics: &str) -> Option<IcalEvent> {
    let mut e = build(&component(ics, "VEVENT")?)?;
    e.reminder = parse_reminder(ics, &e);
    Some(e)
}

/// Notice of the main VEVENT. With several, the closest to the start. Email alarms do not count:
/// the server sends them.
fn parse_reminder(ics: &str, e: &IcalEvent) -> Reminder {
    let mut minutes: Vec<i64> = Vec::new();
    let (mut in_event, mut exception) = (false, false);
    let mut found: Vec<i64> = Vec::new();
    let mut alarm: Option<Vec<Property>> = None;
    for line in unfold(ics) {
        let Some(p) = parse_line(&line) else { continue };
        let value = p.value.trim().to_ascii_uppercase();
        match (p.name.as_str(), value.as_str()) {
            ("BEGIN", "VEVENT") => (in_event, exception) = (true, false),
            ("END", "VEVENT") => {
                in_event = false;
                if !exception {
                    minutes = std::mem::take(&mut found);
                    break;
                }
                found.clear();
            }
            ("BEGIN", "VALARM") if in_event => alarm = Some(Vec::new()),
            ("END", "VALARM") => {
                found.extend(alarm.take().and_then(|a| alarm_minutes(&a, e)));
            }
            ("RECURRENCE-ID", _) if alarm.is_none() => exception = true,
            _ => {
                if let Some(a) = &mut alarm {
                    a.push(p);
                }
            }
        }
    }
    match minutes.into_iter().min_by_key(|m| (m.abs(), *m)) {
        Some(m) => {
            let max = i64::from(MAX_REMINDER_MINUTES);
            Reminder::Minutes(m.clamp(-max, max) as i32)
        }
        None => Reminder::Default,
    }
}

/// Minutes before the start at which a VALARM goes off.
fn alarm_minutes(alarm: &[Property], e: &IcalEvent) -> Option<i64> {
    let get = |n: &str| alarm.iter().find(|p| p.name == n);
    let action = get("ACTION").map(|p| p.value.trim().to_ascii_uppercase());
    if matches!(action.as_deref(), Some("EMAIL" | "NONE")) {
        return None;
    }
    let t = get("TRIGGER")?;
    let before = match parse_duration(t.value.trim()) {
        Some(d) if t.param("RELATED").is_some_and(|r| r.eq_ignore_ascii_case("END")) => {
            e.start - e.end - d
        }
        Some(d) => -d,
        // Absolute; an all-day event starts at 00:00 local time.
        None => {
            let at = parse_time(t)?.0;
            let start = if e.all_day {
                Local.from_local_datetime(&e.start.naive_utc()).earliest()?.to_utc()
            } else {
                e.start
            };
            start - at
        }
    };
    Some(before.num_minutes())
}

/// Data of a VTODO. Dates in UTC; `all_day`: DUE is a date without time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IcalTodo {
    pub uid: String,
    pub summary: String,
    pub description: String,
    pub due: Option<DateTime<Utc>>,
    pub all_day: bool,
    pub priority: u8,
    pub status: TaskStatus,
    pub percent: u8,
    pub completed: Option<DateTime<Utc>>,
    /// UID of the task it is a subtask of.
    pub parent_uid: Option<String>,
    /// UIDs of the tasks to finish before (RFC 9253).
    pub depends_on: Vec<String>,
    pub labels: Vec<String>,
}

/// Reads the main VTODO of an iCalendar object.
pub fn parse_todo(ics: &str) -> Option<IcalTodo> {
    let props = component(ics, "VTODO")?;
    let get = |n: &str| props.iter().find(|p| p.name == n);
    let text = |n: &str| get(n).map(|p| unescape(&p.value)).unwrap_or_default();
    let num = |n: &str| get(n).and_then(|p| p.value.trim().parse::<u8>().ok());
    let due = get("DUE").and_then(parse_time);
    let mut status = get("STATUS").map(|p| TaskStatus::from_ical(&p.value)).unwrap_or_default();
    let completed = get("COMPLETED").and_then(parse_time).map(|(t, _)| t);
    // Some clients only set COMPLETED.
    if completed.is_some() && get("STATUS").is_none() {
        status = TaskStatus::Completed;
    }
    let (mut parent_uid, mut depends_on, mut labels) = (None, Vec::new(), Vec::new());
    for p in &props {
        match p.name.as_str() {
            // Without RELTYPE, it is the parent.
            "RELATED-TO" => {
                let uid = unescape(p.value.trim());
                match p.param("RELTYPE").map(str::to_ascii_uppercase).as_deref() {
                    None | Some("PARENT") => parent_uid = Some(uid).filter(|u| !u.is_empty()),
                    Some("DEPENDS-ON") => depends_on.push(uid),
                    _ => {}
                }
            }
            "CATEGORIES" => labels.extend(
                split_escaped(&p.value, ',')
                    .iter()
                    .map(|c| unescape(c).trim().to_string())
                    .filter(|c| !c.is_empty()),
            ),
            _ => {}
        }
    }
    Some(IcalTodo {
        uid: text("UID"),
        summary: text("SUMMARY"),
        description: text("DESCRIPTION"),
        due: due.map(|(t, _)| t),
        all_day: due.is_some_and(|(_, d)| d),
        priority: num("PRIORITY").unwrap_or(0).min(9),
        status,
        percent: num("PERCENT-COMPLETE").unwrap_or(0).min(100),
        completed,
        parent_uid,
        depends_on,
        labels,
    })
}

/// Full iCalendar object with a VTODO.
pub fn todo_to_ics(t: &IcalTodo) -> String {
    let mut out = String::new();
    let mut put = |l: String| fold(&l, &mut out);
    let utc = |d: &DateTime<Utc>| d.format("%Y%m%dT%H%M%SZ").to_string();
    put("BEGIN:VCALENDAR".into());
    put("VERSION:2.0".into());
    put("PRODID:-//Rustlook//Rustlook//EN".into());
    put("BEGIN:VTODO".into());
    put(format!("UID:{}", t.uid));
    put(format!("DTSTAMP:{}", utc(&Utc::now())));
    put(format!("SUMMARY:{}", escape(&t.summary)));
    if !t.description.is_empty() {
        put(format!("DESCRIPTION:{}", escape(&t.description)));
    }
    match (t.due, t.all_day) {
        (Some(d), true) => put(format!("DUE;VALUE=DATE:{}", d.format("%Y%m%d"))),
        (Some(d), false) => put(format!("DUE:{}", utc(&d))),
        (None, _) => {}
    }
    if t.priority > 0 {
        put(format!("PRIORITY:{}", t.priority.min(9)));
    }
    put(format!("STATUS:{}", t.status.as_ical()));
    if t.percent > 0 {
        put(format!("PERCENT-COMPLETE:{}", t.percent.min(100)));
    }
    if let Some(c) = t.completed {
        put(format!("COMPLETED:{}", utc(&c)));
    }
    if let Some(p) = &t.parent_uid {
        put(format!("RELATED-TO;RELTYPE=PARENT:{}", escape(p)));
    }
    for d in &t.depends_on {
        put(format!("RELATED-TO;RELTYPE=DEPENDS-ON:{}", escape(d)));
    }
    if !t.labels.is_empty() {
        let labels: Vec<_> = t.labels.iter().map(|l| escape(l)).collect();
        put(format!("CATEGORIES:{}", labels.join(",")));
    }
    put("END:VTODO".into());
    put("END:VCALENDAR".into());
    out
}

fn build(props: &[Property]) -> Option<IcalEvent> {
    let get = |n: &str| props.iter().find(|p| p.name == n);
    let text = |n: &str| get(n).map(|p| unescape(&p.value)).unwrap_or_default();
    let (start, all_day) = parse_time(get("DTSTART")?)?;
    let end = match (get("DTEND").and_then(parse_time), get("DURATION")) {
        (Some((e, _)), _) => e,
        (None, Some(d)) => start + parse_duration(d.value.trim())?,
        (None, None) if all_day => start + Duration::days(1),
        (None, None) => start,
    };
    Some(IcalEvent {
        uid: text("UID"),
        summary: text("SUMMARY"),
        description: text("DESCRIPTION"),
        location: text("LOCATION"),
        start,
        end: end.max(start),
        all_day,
        rrule: get("RRULE").map(|p| p.value.trim().to_string()).filter(|r| !r.is_empty()),
        reminder: Reminder::Default,
    })
}

/// Full iCalendar object with a VEVENT.
pub fn to_ics(e: &IcalEvent) -> String {
    let mut out = String::new();
    let mut put = |l: String| fold(&l, &mut out);
    put("BEGIN:VCALENDAR".into());
    put("VERSION:2.0".into());
    put("PRODID:-//Rustlook//Rustlook//EN".into());
    put("BEGIN:VEVENT".into());
    put(format!("UID:{}", e.uid));
    put(format!("DTSTAMP:{}", Utc::now().format("%Y%m%dT%H%M%SZ")));
    if e.all_day {
        put(format!("DTSTART;VALUE=DATE:{}", e.start.format("%Y%m%d")));
        put(format!("DTEND;VALUE=DATE:{}", e.end.format("%Y%m%d")));
    } else {
        put(format!("DTSTART:{}", e.start.format("%Y%m%dT%H%M%SZ")));
        put(format!("DTEND:{}", e.end.format("%Y%m%dT%H%M%SZ")));
    }
    put(format!("SUMMARY:{}", escape(&e.summary)));
    if !e.location.is_empty() {
        put(format!("LOCATION:{}", escape(&e.location)));
    }
    if !e.description.is_empty() {
        put(format!("DESCRIPTION:{}", escape(&e.description)));
    }
    if let Some(r) = &e.rrule {
        put(format!("RRULE:{r}"));
    }
    if let Reminder::Minutes(m) = e.reminder {
        put("BEGIN:VALARM".into());
        put("ACTION:DISPLAY".into());
        put(format!("DESCRIPTION:{}", escape(&e.summary)));
        put(format!("TRIGGER:{}PT{}M", if m > 0 { "-" } else { "" }, m.unsigned_abs()));
        put("END:VALARM".into());
    }
    put("END:VEVENT".into());
    put("END:VCALENDAR".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn parses_tzid_alarm_and_exceptions() {
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:abc\r\n\
            DTSTART;TZID=Europe/Madrid:20260716T180000\r\nDURATION:PT1H30M\r\n\
            SUMMARY:Yoga\\, con Ana\r\nRRULE:FREQ=WEEKLY\r\n\
            BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:No\r\nEND:VALARM\r\n\
            END:VEVENT\r\nBEGIN:VEVENT\r\nUID:abc\r\nRECURRENCE-ID:20260723T160000Z\r\n\
            DTSTART:20260723T170000Z\r\nSUMMARY:Movida\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let e = parse_event(ics).unwrap();
        assert_eq!(e.uid, "abc");
        assert_eq!(e.summary, "Yoga, con Ana");
        assert_eq!(e.description, ""); // the VALARM's does not count
        // 18:00 in Madrid in summer = 16:00 UTC.
        assert_eq!(e.start, Utc.with_ymd_and_hms(2026, 7, 16, 16, 0, 0).unwrap());
        assert_eq!(e.end - e.start, Duration::minutes(90));
        assert_eq!(e.rrule.as_deref(), Some("FREQ=WEEKLY"));
    }

    #[test]
    fn all_day_and_roundtrip() {
        let ics =
            "BEGIN:VEVENT\nUID:x\nDTSTART;VALUE=DATE:20261224\nSUMMARY:Nochebuena\nEND:VEVENT";
        let e = parse_event(ics).unwrap();
        assert!(e.all_day);
        assert_eq!(e.end - e.start, Duration::days(1));
        let back = parse_event(&to_ics(&e)).unwrap();
        assert_eq!(back, e);

        let timed = IcalEvent {
            uid: "y@rustlook".into(),
            summary: "Reunión; importante".into(),
            description: "Línea 1\nLínea 2".into(),
            location: "Sala, 2".into(),
            start: Utc.with_ymd_and_hms(2026, 12, 18, 9, 0, 0).unwrap(),
            end: Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap(),
            all_day: false,
            rrule: Some("FREQ=DAILY;COUNT=3".into()),
            reminder: Reminder::Minutes(30),
        };
        assert_eq!(parse_event(&to_ics(&timed)).unwrap(), timed);
    }

    #[test]
    fn reminders() {
        let read = |all_day: bool, alarms: &str| {
            let when = if all_day {
                "DTSTART;VALUE=DATE:20261218"
            } else {
                "DTSTART:20261218T090000Z\nDTEND:20261218T100000Z"
            };
            let ics = format!(
                "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x\nRECURRENCE-ID:20261217T090000Z\n\
                 DTSTART:20261217T110000Z\nBEGIN:VALARM\nTRIGGER:-PT99M\nEND:VALARM\nEND:VEVENT\n\
                 BEGIN:VEVENT\nUID:x\n{when}\nSUMMARY:X\n{alarms}END:VEVENT\nEND:VCALENDAR"
            );
            parse_event(&ics).unwrap()
        };
        let alarm = |action: &str, trigger: &str| {
            format!("BEGIN:VALARM\nACTION:{action}\nTRIGGER{trigger}\nEND:VALARM\n")
        };
        let get = |alarms: &str| read(false, alarms).reminder;
        assert_eq!(get(""), Reminder::Default);
        assert_eq!(get(&alarm("DISPLAY", ":-P1D")), Reminder::Minutes(1440));
        assert_eq!(get(&alarm("AUDIO", ";RELATED=END:-PT70M")), Reminder::Minutes(10));
        let absolute = ";VALUE=DATE-TIME:20261218T084500Z";
        assert_eq!(get(&alarm("DISPLAY", absolute)), Reminder::Minutes(15));
        assert_eq!(get(&alarm("EMAIL", ":-PT5M")), Reminder::Default);
        let two = alarm("DISPLAY", ":-P1D") + &alarm("DISPLAY", ":-PT10M");
        assert_eq!(get(&two), Reminder::Minutes(10));
        // All day, at 9:00: after the start. It is written the same way.
        let e = read(true, &alarm("DISPLAY", ":PT9H"));
        assert_eq!(e.reminder, Reminder::Minutes(-540));
        assert_eq!(parse_event(&to_ics(&e)).unwrap(), e);
        let e = IcalEvent { reminder: Reminder::Minutes(0), ..e };
        assert_eq!(parse_event(&to_ics(&e)).unwrap(), e);
    }

    #[test]
    fn todos() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:e\r\nDTSTART:20261218T090000Z\r\n\
            END:VEVENT\r\nBEGIN:VTODO\r\nUID:t1\r\nSUMMARY:Llamar\\, ya\r\n\
            DUE;VALUE=DATE:20261224\r\nPRIORITY:1\r\nPERCENT-COMPLETE:40\r\n\
            STATUS:IN-PROCESS\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nEND:VALARM\r\n\
            END:VTODO\r\nEND:VCALENDAR\r\n";
        let t = parse_todo(ics).unwrap();
        assert_eq!((t.uid.as_str(), t.summary.as_str()), ("t1", "Llamar, ya"));
        assert_eq!(t.due, Some(Utc.with_ymd_and_hms(2026, 12, 24, 0, 0, 0).unwrap()));
        assert!(t.all_day);
        assert_eq!((t.priority, t.percent, t.status), (1, 40, TaskStatus::InProcess));
        assert_eq!(parse_todo(&todo_to_ics(&t)).unwrap(), t);
        // A VEVENT is not a task, nor the other way round.
        assert!(parse_todo(&to_ics(&parse_event(ics).unwrap())).is_none());
        assert!(parse_event(&todo_to_ics(&t)).is_none());

        let done = "BEGIN:VTODO\nUID:t2\nSUMMARY:Hecha\nDUE:20261201T100000Z\n\
            COMPLETED:20261202T080000Z\nEND:VTODO";
        let t = parse_todo(done).unwrap();
        assert_eq!(t.status, TaskStatus::Completed);
        assert!(!t.all_day);
        assert_eq!(t.completed, Some(Utc.with_ymd_and_hms(2026, 12, 2, 8, 0, 0).unwrap()));
        assert_eq!(parse_todo(&todo_to_ics(&t)).unwrap(), t);
    }

    #[test]
    fn todo_relations_and_labels() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:c\r\nSUMMARY:Pintar\r\n\
            RELATED-TO:p\r\nRELATED-TO;RELTYPE=DEPENDS-ON:a\r\n\
            RELATED-TO;RELTYPE=\"DEPENDS-ON\":b\r\nRELATED-TO;RELTYPE=SIBLING:x\r\n\
            CATEGORIES:Casa,Fin\\, de semana\r\nCATEGORIES:Obra\r\n\
            END:VTODO\r\nEND:VCALENDAR\r\n";
        let t = parse_todo(ics).unwrap();
        assert_eq!(t.parent_uid.as_deref(), Some("p"));
        assert_eq!(t.depends_on, ["a", "b"]);
        assert_eq!(t.labels, ["Casa", "Fin, de semana", "Obra"]);
        assert_eq!(parse_todo(&todo_to_ics(&t)).unwrap(), t);
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("P1DT2H"), Some(Duration::hours(26)));
        assert_eq!(parse_duration("-PT15M"), Some(Duration::minutes(-15)));
        assert_eq!(parse_duration("P2W"), Some(Duration::weeks(2)));
        assert_eq!(parse_duration("1H"), None);
    }
}
