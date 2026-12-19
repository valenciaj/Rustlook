// SPDX-License-Identifier: GPL-3.0-or-later
//! Eventos iCalendar (RFC 5545): lo que Rustlook guarda de un VEVENT.

use crate::text::{Property, escape, fold, parse_line, unescape, unfold};
use chrono::{DateTime, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use rustlook_core::TaskStatus;

/// Datos de un VEVENT. Las horas en UTC; los de día completo a las 00:00 UTC.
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
}

fn parse_naive(v: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok()
}

/// Fecha u hora de DTSTART/DTEND. Devuelve (instante, ¿es fecha sin hora?).
fn parse_time(p: &Property) -> Option<(DateTime<Utc>, bool)> {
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
        // Hora «flotante» o zona desconocida: la del equipo.
        None => Local.from_local_datetime(&naive).earliest()?.to_utc(),
    };
    Some((t, false))
}

/// Duración ISO 8601 de iCalendar (`PT1H30M`, `P1D`, `-PT15M`...).
fn parse_duration(v: &str) -> Option<Duration> {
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

/// Propiedades del componente `name` principal (VEVENT, VTODO) de un objeto
/// iCalendar: no las excepciones con RECURRENCE-ID ni los VALARM de dentro.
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

/// Lee el VEVENT principal de un objeto iCalendar (no las excepciones con RECURRENCE-ID).
pub fn parse_event(ics: &str) -> Option<IcalEvent> {
    build(&component(ics, "VEVENT")?)
}

/// Datos de un VTODO. Las fechas en UTC; `all_day`: DUE es una fecha sin hora.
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
}

/// Lee el VTODO principal de un objeto iCalendar.
pub fn parse_todo(ics: &str) -> Option<IcalTodo> {
    let props = component(ics, "VTODO")?;
    let get = |n: &str| props.iter().find(|p| p.name == n);
    let text = |n: &str| get(n).map(|p| unescape(&p.value)).unwrap_or_default();
    let num = |n: &str| get(n).and_then(|p| p.value.trim().parse::<u8>().ok());
    let due = get("DUE").and_then(parse_time);
    let mut status = get("STATUS").map(|p| TaskStatus::from_ical(&p.value)).unwrap_or_default();
    let completed = get("COMPLETED").and_then(parse_time).map(|(t, _)| t);
    // Algunos clientes solo ponen COMPLETED.
    if completed.is_some() && get("STATUS").is_none() {
        status = TaskStatus::Completed;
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
    })
}

/// Objeto iCalendar completo con un VTODO.
pub fn todo_to_ics(t: &IcalTodo) -> String {
    let mut out = String::new();
    let mut put = |l: String| fold(&l, &mut out);
    let utc = |d: &DateTime<Utc>| d.format("%Y%m%dT%H%M%SZ").to_string();
    put("BEGIN:VCALENDAR".into());
    put("VERSION:2.0".into());
    put("PRODID:-//Rustlook//Rustlook//ES".into());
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
    })
}

/// Objeto iCalendar completo con un VEVENT.
pub fn to_ics(e: &IcalEvent) -> String {
    let mut out = String::new();
    let mut put = |l: String| fold(&l, &mut out);
    put("BEGIN:VCALENDAR".into());
    put("VERSION:2.0".into());
    put("PRODID:-//Rustlook//Rustlook//ES".into());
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
        assert_eq!(e.description, ""); // la del VALARM no cuenta
        // 18:00 en Madrid en verano = 16:00 UTC.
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
        };
        assert_eq!(parse_event(&to_ics(&timed)).unwrap(), timed);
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
        // Un VEVENT no es una tarea, ni al revés.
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
    fn durations() {
        assert_eq!(parse_duration("P1DT2H"), Some(Duration::hours(26)));
        assert_eq!(parse_duration("-PT15M"), Some(Duration::minutes(-15)));
        assert_eq!(parse_duration("P2W"), Some(Duration::weeks(2)));
        assert_eq!(parse_duration("1H"), None);
    }
}
