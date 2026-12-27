// SPDX-License-Identifier: GPL-3.0-or-later
//! Meeting invitations (iTIP, RFC 5546): reads and writes the iCalendar object that travels by
//! mail, with its method, organizer and guests.

use crate::ical::{parse_duration, parse_naive, parse_time};
use crate::text::{Property, escape, fold, parse_line, unescape, unfold};
use chrono::{
    DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone, Utc,
    Weekday,
};
use rustlook_core::{Address, Attendance, Guest, Invitation, InvitationMethod};

/// A component (`BEGIN`...`END`) with what is inside.
#[derive(Default)]
pub(crate) struct Component {
    pub(crate) name: String,
    pub(crate) props: Vec<Property>,
    pub(crate) children: Vec<Component>,
}

impl Component {
    pub(crate) fn get(&self, name: &str) -> Option<&Property> {
        self.props.iter().find(|p| p.name == name)
    }

    pub(crate) fn text(&self, name: &str) -> String {
        self.get(name).map(|p| unescape(&p.value)).unwrap_or_default()
    }
}

/// Reads the components of an iCalendar object as a tree.
pub(crate) fn tree(ics: &str) -> Component {
    let mut stack = vec![Component::default()];
    for p in unfold(ics).iter().filter_map(|l| parse_line(l)) {
        match p.name.as_str() {
            "BEGIN" => stack.push(Component {
                name: p.value.trim().to_ascii_uppercase(),
                ..Default::default()
            }),
            "END" if stack.len() > 1 => {
                let done = stack.pop().unwrap_or_default();
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(done);
                }
            }
            "END" => {}
            _ => {
                if let Some(c) = stack.last_mut() {
                    c.props.push(p);
                }
            }
        }
    }
    stack.swap_remove(0)
}

/// Offset in seconds of a TZOFFSETTO (`+0100`, `-0330`).
fn parse_offset(v: &str) -> Option<i64> {
    let v = v.trim();
    let (sign, digits) = match v.strip_prefix('-') {
        Some(d) => (-1, d),
        None => (1, v.strip_prefix('+').unwrap_or(v)),
    };
    let n = |r: std::ops::Range<usize>| digits.get(r)?.parse::<i64>().ok();
    Some(sign * (n(0..2)? * 3600 + n(2..4)? * 60 + n(4..6).unwrap_or(0)))
}

fn weekday(code: &str) -> Option<Weekday> {
    Some(match code {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

/// Last time that a STANDARD or DAYLIGHT section came into force at or before `at`.
fn last_onset(section: &Component, at: NaiveDateTime) -> Option<NaiveDateTime> {
    let first = parse_naive(section.get("DTSTART")?.value.trim())?;
    if first > at {
        return None;
    }
    let Some(rule) = section.get("RRULE").map(|p| p.value.to_ascii_uppercase()) else {
        return Some(first);
    };
    let field = |name: &str| {
        rule.split(';')
            .find_map(|f| f.trim().split_once('=').filter(|(k, _)| *k == name))
            .map(|f| f.1)
    };
    let month = field("BYMONTH").and_then(|m| m.parse().ok()).unwrap_or(first.month());
    let until = field("UNTIL").and_then(|u| NaiveDate::parse_from_str(u.get(..8)?, "%Y%m%d").ok());
    let in_year = |year: i32| -> Option<NaiveDateTime> {
        let day = match field("BYDAY") {
            None => NaiveDate::from_ymd_opt(year, month, first.day())?,
            Some(by) => {
                let (n, code) = by.split_at_checked(by.len().checked_sub(2)?)?;
                nth_weekday(year, month, weekday(code)?, n.parse().unwrap_or(1))?
            }
        };
        Some(day.and_time(first.time()))
    };
    // This year's change or, if it is still to come, last year's.
    [at.year(), at.year() - 1]
        .into_iter()
        .filter_map(in_year)
        .find(|d| *d <= at && until.is_none_or(|u| d.date() <= u))
        .filter(|d| *d >= first)
        .or(Some(first))
}

/// The `n`th `day` of the month; negative, counting from the end.
fn nth_weekday(year: i32, month: u32, day: Weekday, n: i32) -> Option<NaiveDate> {
    if n > 0 {
        return NaiveDate::from_weekday_of_month_opt(year, month, day, n.try_into().ok()?);
    }
    let next = NaiveDate::from_ymd_opt(year + month as i32 / 12, month % 12 + 1, 1)?;
    let last = next.pred_opt()?;
    let back = (last.weekday().num_days_from_monday() + 7 - day.num_days_from_monday()) % 7;
    last.checked_sub_signed(Duration::days(i64::from(back) + 7 * i64::from(-n - 1)))
}

/// Date or time of a property. Outlook names the zones its own way ("Romance Standard Time") and
/// defines them in a VTIMEZONE: those are worked out from there.
pub(crate) fn time(cal: &Component, p: &Property) -> Option<(DateTime<Utc>, bool)> {
    let v = p.value.trim();
    let zone = p
        .param("TZID")
        .filter(|tz| !v.ends_with('Z') && v.len() > 8 && tz.parse::<chrono_tz::Tz>().is_err());
    let defined = zone.and_then(|tz| {
        let vtz = cal
            .children
            .iter()
            .find(|c| c.name == "VTIMEZONE" && c.get("TZID").is_some_and(|t| t.value == tz))?;
        let at = parse_naive(v)?;
        let section = vtz
            .children
            .iter()
            .filter_map(|s| Some((last_onset(s, at)?, s)))
            .max_by_key(|(onset, _)| *onset)
            .map(|(_, s)| s)
            .or_else(|| vtz.children.first())?;
        let offset = parse_offset(&section.get("TZOFFSETTO")?.value)?;
        Some((at - Duration::seconds(offset)).and_utc())
    });
    match defined {
        Some(t) => Some((t, false)),
        None => parse_time(p),
    }
}

/// Address of an ORGANIZER or ATTENDEE.
fn address(p: &Property) -> Option<Address> {
    let v = p.value.trim();
    let email = match v.get(..7) {
        Some(scheme) if scheme.eq_ignore_ascii_case("mailto:") => &v[7..],
        // Some servers put their own identifier as the value and the address aside.
        _ => p.param("EMAIL").unwrap_or(v),
    };
    let email = email.trim();
    if !email.contains('@') || email.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let name = p.param("CN").map(str::trim).filter(|n| !n.is_empty() && *n != email);
    Some(Address { name: name.map(str::to_string), email: email.to_string() })
}

/// Reads an invitation. `None` if the object is not one (no method, or it only publishes events).
pub fn parse(ics: &str) -> Option<Invitation> {
    let root = tree(ics);
    let cal = root.children.iter().find(|c| c.name == "VCALENDAR")?;
    let method = InvitationMethod::from_ical(&cal.get("METHOD")?.value)?;
    // The meeting itself, if it comes along with changes to single days.
    let events = || cal.children.iter().filter(|c| c.name == "VEVENT");
    let ev = events().find(|e| e.get("RECURRENCE-ID").is_none()).or_else(|| events().next())?;

    let uid = ev.text("UID").trim().to_string();
    if uid.is_empty() || uid.contains(char::is_control) {
        return None;
    }
    let stamp = ev.get("DTSTAMP").and_then(|p| time(cal, p)).map(|t| t.0);
    let (start, all_day) = match ev.get("DTSTART") {
        Some(p) => time(cal, p)?,
        // An answer or a cancellation may leave out the time.
        None if method != InvitationMethod::Request => (stamp?, false),
        None => return None,
    };
    let end = match (ev.get("DTEND").and_then(|p| time(cal, p)), ev.get("DURATION")) {
        (Some((e, _)), _) => e,
        (None, Some(d)) => start + parse_duration(d.value.trim())?,
        (None, None) if all_day => start + Duration::days(1),
        (None, None) => start,
    };
    Some(Invitation {
        method,
        uid,
        sequence: ev.get("SEQUENCE").and_then(|p| p.value.trim().parse().ok()).unwrap_or(0),
        stamp: stamp.unwrap_or(DateTime::UNIX_EPOCH),
        organizer: ev.get("ORGANIZER").and_then(address),
        guests: ev
            .props
            .iter()
            .filter(|p| p.name == "ATTENDEE")
            // Meeting rooms and the like are not people.
            .filter(|p| {
                !p.param("CUTYPE").is_some_and(|t| {
                    t.eq_ignore_ascii_case("ROOM") || t.eq_ignore_ascii_case("RESOURCE")
                })
            })
            .filter_map(|p| {
                let status = p.param("PARTSTAT").map(Attendance::from_ical).unwrap_or_default();
                Some(Guest { address: address(p)?, status })
            })
            .collect(),
        summary: ev.text("SUMMARY"),
        description: ev.text("DESCRIPTION"),
        location: ev.text("LOCATION"),
        start,
        end: end.max(start),
        all_day,
        rrule: ev
            .get("RRULE")
            .map(|p| p.value.chars().filter(|c| !c.is_control()).collect::<String>())
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty()),
        recurrence_id: ev.get("RECURRENCE-ID").and_then(|p| time(cal, p)).map(|t| t.0),
    })
}

/// Parameter value, quoted. Quotes and control characters cannot be represented.
fn quoted(v: &str) -> String {
    format!("\"{}\"", v.chars().filter(|c| *c != '"' && !c.is_control()).collect::<String>())
}

fn person(name: &str, params: &str, a: &Address) -> String {
    let cn = a.name.as_deref().map(|n| format!(";CN={}", quoted(n))).unwrap_or_default();
    format!("{name}{cn}{params}:mailto:{}", a.email)
}

fn offset_text(seconds: i32) -> String {
    let (sign, s) = if seconds < 0 { ('-', -seconds) } else { ('+', seconds) };
    format!("{sign}{:02}{:02}", s / 3600, s / 60 % 60)
}

/// VTIMEZONE of `tz` with the changes of `year` repeated every year.
pub(crate) fn timezone(tz: chrono_tz::Tz, year: i32) -> Option<Vec<String>> {
    let offset =
        |t: DateTime<Utc>| tz.offset_from_utc_datetime(&t.naive_utc()).fix().local_minus_utc();
    let start = NaiveDate::from_ymd_opt(year, 1, 1)?.and_time(NaiveTime::MIN).and_utc();
    let changes: Vec<_> = (0..366 * 24)
        .map(|h| start + Duration::hours(h))
        .filter(|t| t.year() == year && offset(*t) != offset(*t - Duration::hours(1)))
        .map(|t| (t, offset(t - Duration::hours(1)), offset(t)))
        .collect();
    let mut out = vec!["BEGIN:VTIMEZONE".to_string(), format!("TZID:{}", tz.name())];
    let mut section = |name: &str, at: NaiveDateTime, from, to, rule: Option<String>| {
        out.push(format!("BEGIN:{name}"));
        out.push(format!("DTSTART:{}", at.format("%Y%m%dT%H%M%S")));
        out.push(format!("TZOFFSETFROM:{}", offset_text(from)));
        out.push(format!("TZOFFSETTO:{}", offset_text(to)));
        out.extend(rule.map(|r| format!("RRULE:{r}")));
        out.push(format!("END:{name}"));
    };
    if let [_, _] = changes[..] {
        for (t, from, to) in changes {
            // The change is written in the time that was in force until then. It is placed years
            // back so that it also covers the start of the first year.
            let local = (t + Duration::seconds(from.into())).naive_utc();
            let day = local.date();
            let last = (day + Duration::days(7)).month() != day.month();
            let n = if last { -1 } else { (day.day() as i32 - 1) / 7 + 1 };
            let code = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
                [day.weekday().num_days_from_monday() as usize];
            let first = nth_weekday(1970, day.month(), day.weekday(), n)?.and_time(local.time());
            let rule = format!("FREQ=YEARLY;BYMONTH={};BYDAY={n}{code}", day.month());
            section(if to > from { "DAYLIGHT" } else { "STANDARD" }, first, from, to, Some(rule));
        }
    } else {
        let now = offset(start);
        let first = NaiveDate::from_ymd_opt(1970, 1, 1)?.and_time(NaiveTime::MIN);
        section("STANDARD", first, now, now, None);
    }
    out.push("END:VTIMEZONE".into());
    Some(out)
}

/// Writes the iCalendar object to send. A recurring meeting goes in the `tz` zone (IANA), so that
/// it stays at the same time in summer and winter; the rest, in UTC.
pub fn to_ics(i: &Invitation, tz: &str) -> String {
    let utc = |d: DateTime<Utc>| d.format("%Y%m%dT%H%M%SZ").to_string();
    let zone = tz
        .parse::<chrono_tz::Tz>()
        .ok()
        .filter(|tz| i.rrule.is_some() && !i.all_day && *tz != chrono_tz::UTC)
        .and_then(|tz| Some((tz, timezone(tz, i.start.year())?)));
    let when = |name: &str, d: DateTime<Utc>| match &zone {
        _ if i.all_day => format!("{name};VALUE=DATE:{}", d.format("%Y%m%d")),
        Some((tz, _)) => {
            let local = d.with_timezone(tz);
            format!("{name};TZID={}:{}", tz.name(), local.format("%Y%m%dT%H%M%S"))
        }
        None => format!("{name}:{}", utc(d)),
    };

    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".into(),
        "PRODID:-//Rustlook//Rustlook//EN".into(),
        "CALSCALE:GREGORIAN".into(),
        format!("METHOD:{}", i.method.as_ical()),
    ];
    if let Some((_, definition)) = &zone {
        lines.extend(definition.iter().cloned());
    }
    lines.push("BEGIN:VEVENT".into());
    lines.push(format!("UID:{}", escape(&i.uid)));
    lines.push(format!("DTSTAMP:{}", utc(i.stamp)));
    lines.push(format!("SEQUENCE:{}", i.sequence));
    lines.extend(i.recurrence_id.map(|d| when("RECURRENCE-ID", d)));
    lines.push(when("DTSTART", i.start));
    lines.push(when("DTEND", i.end));
    lines.push(format!("SUMMARY:{}", escape(&i.summary)));
    if !i.location.is_empty() {
        lines.push(format!("LOCATION:{}", escape(&i.location)));
    }
    if !i.description.is_empty() {
        lines.push(format!("DESCRIPTION:{}", escape(&i.description)));
    }
    lines.extend(i.rrule.as_ref().map(|r| format!("RRULE:{r}")));
    lines.extend(i.organizer.as_ref().map(|o| person("ORGANIZER", "", o)));
    for g in &i.guests {
        let status = g.status.as_ical();
        let params = if i.method == InvitationMethod::Request {
            format!(";ROLE=REQ-PARTICIPANT;PARTSTAT={status};RSVP=TRUE")
        } else {
            format!(";PARTSTAT={status}")
        };
        lines.push(person("ATTENDEE", &params, &g.address));
    }
    let status = if i.method == InvitationMethod::Cancel { "CANCELLED" } else { "CONFIRMED" };
    if i.method != InvitationMethod::Reply {
        lines.push(format!("STATUS:{status}"));
    }
    lines.push("END:VEVENT".into());
    lines.push("END:VCALENDAR".into());
    let mut out = String::new();
    for l in lines {
        // A stray carriage return would break the line.
        fold(&l.replace(['\r', '\n'], ""), &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(y: i32, m: u32, d: u32, h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap()
    }

    fn addr(name: Option<&str>, email: &str) -> Address {
        Address { name: name.map(Into::into), email: email.into() }
    }

    fn meeting() -> Invitation {
        Invitation {
            method: InvitationMethod::Request,
            uid: "m1@rustlook".into(),
            sequence: 2,
            stamp: utc(2026, 12, 1, 8),
            organizer: Some(addr(Some("Ana Pérez"), "ana@example.com")),
            guests: vec![
                Guest { address: addr(None, "luis@example.org"), status: Attendance::Accepted },
                Guest {
                    address: addr(Some("Marín, Sofía; jefa: diseño"), "sofia@example.org"),
                    status: Attendance::NeedsAction,
                },
            ],
            summary: "Diseño, revisión".into(),
            description: "Línea 1\nLínea 2".into(),
            location: "Sala 2".into(),
            start: utc(2026, 12, 18, 9),
            end: utc(2026, 12, 18, 10),
            all_day: false,
            rrule: None,
            recurrence_id: None,
        }
    }

    #[test]
    fn roundtrip() {
        let i = meeting();
        assert_eq!(parse(&to_ics(&i, "Europe/Madrid")).unwrap(), i);
        let day = Invitation {
            all_day: true,
            start: utc(2026, 12, 18, 0),
            end: utc(2026, 12, 19, 0),
            method: InvitationMethod::Cancel,
            ..i.clone()
        };
        assert_eq!(parse(&to_ics(&day, "Europe/Madrid")).unwrap(), day);
        let one = Invitation {
            method: InvitationMethod::Reply,
            recurrence_id: Some(utc(2026, 12, 18, 8)),
            ..i
        };
        assert_eq!(parse(&to_ics(&one, "UTC")).unwrap(), one);
    }

    #[test]
    fn recurring_keeps_the_zone() {
        for (tz, summer) in [("Europe/Madrid", 7), ("America/New_York", 3), ("Asia/Tokyo", 7)] {
            for start in [utc(2026, 1, 12, 9), utc(2026, summer, 13, 9), utc(2026, 11, 30, 9)] {
                let i = Invitation {
                    rrule: Some("FREQ=WEEKLY".into()),
                    start,
                    end: start + Duration::hours(1),
                    ..meeting()
                };
                let ics = to_ics(&i, tz);
                assert!(ics.contains(&format!("DTSTART;TZID={tz}:")), "{ics}");
                assert_eq!(parse(&ics).unwrap(), i);
                // With a name that only the VTIMEZONE explains, the result is the same.
                assert_eq!(parse(&ics.replace(tz, "Mi zona")).unwrap(), i, "{ics}");
            }
        }
        let ics =
            to_ics(&Invitation { rrule: Some("FREQ=DAILY".into()), ..meeting() }, "Europe/Madrid");
        assert!(ics.contains("RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU\r\n"), "{ics}");
        assert!(ics.contains("DTSTART:19700329T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200"));
    }

    #[test]
    fn outlook_zone() {
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VTIMEZONE\r\n\
            TZID:Pacific Standard Time\r\nBEGIN:STANDARD\r\nDTSTART:16010101T020000\r\n\
            TZOFFSETFROM:-0700\r\nTZOFFSETTO:-0800\r\n\
            RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11\r\nEND:STANDARD\r\n\
            BEGIN:DAYLIGHT\r\nDTSTART:16010101T020000\r\nTZOFFSETFROM:-0800\r\n\
            TZOFFSETTO:-0700\r\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3\r\n\
            END:DAYLIGHT\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\n\
            ORGANIZER;CN=Bea:MAILTO:bea@example.org\r\n\
            ATTENDEE;CUTYPE=ROOM;CN=Sala:mailto:sala@example.org\r\n\
            ATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE;CN=ana@example.com:M\r\n \
            AILTO:ana@example.com\r\nUID:0400\r\nSUMMARY;LANGUAGE=es:Plan\r\n\
            DTSTART;TZID=Pacific Standard Time:HOY\r\nDTSTAMP:20260101T000000Z\r\nSEQUENCE:0\r\n\
            BEGIN:VALARM\r\nDESCRIPTION:REMINDER\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let at = |local: &str| parse(&ics.replace("HOY", local)).unwrap().start;
        assert_eq!(at("20260112T090000"), utc(2026, 1, 12, 17));
        assert_eq!(at("20260713T090000"), utc(2026, 7, 13, 16));
        assert_eq!(at("20261207T090000"), utc(2026, 12, 7, 17));
        let i = parse(&ics.replace("HOY", "20260112T090000")).unwrap();
        assert_eq!(i.organizer, Some(addr(Some("Bea"), "bea@example.org")));
        assert_eq!(i.guests.len(), 1);
        assert_eq!(i.guests[0].address, addr(None, "ana@example.com"));
        assert_eq!(i.description, "");
    }

    #[test]
    fn not_an_invitation_or_malicious() {
        let ics = to_ics(&meeting(), "UTC");
        assert!(parse(&ics.replace("METHOD:REQUEST", "METHOD:PUBLISH")).is_none());
        assert!(parse(&ics.replace("METHOD:REQUEST\r\n", "")).is_none());
        // A UID that smuggles a new line would add properties when written back.
        assert!(parse(&ics.replace("UID:m1", "UID:m1\\nATTACH:x")).is_none());
        let bad = Invitation {
            organizer: Some(addr(Some("Ana\"\r\nATTACH:x"), "ana@example.com")),
            ..meeting()
        };
        assert!(!to_ics(&bad, "UTC").contains("\r\nATTACH"));
    }
}
