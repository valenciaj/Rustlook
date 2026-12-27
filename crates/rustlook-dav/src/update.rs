// SPDX-License-Identifier: GPL-3.0-or-later
//! Changes an event or a task over what the server has. Only what is different is written again:
//! guests, attachments, time zones, the days of a series that were changed on their own and
//! anything else that Rustlook does not know stays as it was.

use crate::ical::{
    IcalEvent, IcalTodo, alarm_minutes, closest, parse_event, parse_time, parse_todo, trigger,
};
use crate::text::{Property, escape, fold, parse_line, unfold};
use chrono::{DateTime, Duration, Local, NaiveDateTime, Utc};
use rustlook_core::Reminder;

/// A component (`BEGIN`...`END`) with its lines as they came.
struct Block {
    name: String,
    parts: Vec<Part>,
}

enum Part {
    Line(String),
    Block(Block),
}

/// Name of the property in a line.
fn name_of(line: &str) -> String {
    parse_line(line).map(|p| p.name).unwrap_or_default()
}

impl Block {
    /// Reads an object. `None` if its components are not well closed.
    fn read(ics: &str) -> Option<Self> {
        let mut stack = vec![Block { name: String::new(), parts: Vec::new() }];
        for line in unfold(ics) {
            let p = parse_line(&line);
            let value = |p: &Property| p.value.trim().to_ascii_uppercase();
            match &p {
                Some(p) if p.name == "BEGIN" => {
                    stack.push(Block { name: value(p), parts: Vec::new() });
                }
                Some(p) if p.name == "END" => {
                    let done = stack.pop().filter(|b| b.name == value(p))?;
                    stack.last_mut()?.parts.push(Part::Block(done));
                }
                _ => stack.last_mut()?.parts.push(Part::Line(line)),
            }
        }
        stack.pop().filter(|_| stack.is_empty())
    }

    fn write(&self) -> String {
        fn put(parts: &[Part], out: &mut String) {
            for p in parts {
                match p {
                    Part::Line(l) => fold(l, out),
                    Part::Block(b) => {
                        fold(&format!("BEGIN:{}", b.name), out);
                        put(&b.parts, out);
                        fold(&format!("END:{}", b.name), out);
                    }
                }
            }
        }
        let mut out = String::new();
        put(&self.parts, &mut out);
        out
    }

    fn blocks(&mut self) -> impl Iterator<Item = &mut Block> {
        self.parts.iter_mut().filter_map(|p| match p {
            Part::Block(b) => Some(b),
            Part::Line(_) => None,
        })
    }

    /// The VCALENDAR. Without one it is not valid, but some servers have them: the whole object.
    fn calendar(&mut self) -> &mut Block {
        let at =
            self.parts.iter().position(|p| matches!(p, Part::Block(b) if b.name == "VCALENDAR"));
        let Some(at) = at else { return self };
        match &mut self.parts[at] {
            Part::Block(b) => b,
            Part::Line(_) => unreachable!("it was a component"),
        }
    }

    fn props(&self) -> impl Iterator<Item = Property> {
        self.parts.iter().filter_map(|p| match p {
            Part::Line(l) => parse_line(l),
            Part::Block(_) => None,
        })
    }

    fn get(&self, name: &str) -> Option<Property> {
        self.props().find(|p| p.name == name)
    }

    fn remove(&mut self, names: &[&str]) {
        self.parts.retain(|p| match p {
            Part::Line(l) => !names.contains(&name_of(l).as_str()),
            Part::Block(_) => true,
        });
    }

    /// Puts `lines` in place of the properties `names`, before the components inside.
    fn replace(&mut self, names: &[&str], lines: impl IntoIterator<Item = String>) {
        let is = |p: &Part| matches!(p, Part::Line(l) if names.contains(&name_of(l).as_str()));
        let at = self
            .parts
            .iter()
            .position(is)
            .or_else(|| self.parts.iter().position(|p| matches!(p, Part::Block(_))))
            .unwrap_or(self.parts.len());
        self.remove(names);
        self.parts.splice(at..at, lines.into_iter().map(Part::Line));
    }

    /// Text property: it goes away if it is empty.
    fn set_text(&mut self, name: &str, value: &str) {
        self.replace(&[name], (!value.is_empty()).then(|| format!("{name}:{}", escape(value))));
    }

    /// Says that it has just been changed.
    fn stamp(&mut self) {
        let now = Utc::now().format("%Y%m%dT%H%M%SZ");
        for name in ["DTSTAMP", "LAST-MODIFIED"] {
            self.replace(&[name], [format!("{name}:{now}")]);
        }
    }
}

/// How a date is written.
#[derive(Clone, PartialEq)]
enum Clock {
    /// Date without time.
    Day,
    Utc,
    /// Without a zone: the computer's.
    Floating,
    Zone(chrono_tz::Tz),
    /// A zone that only the file knows. It is read as the computer's, and so it is written.
    Unknown(String),
}

impl Clock {
    fn of(p: &Property) -> Self {
        if parse_time(p).is_some_and(|(_, day)| day) {
            return Clock::Day;
        }
        match p.param("TZID") {
            _ if p.value.trim().ends_with('Z') => Clock::Utc,
            Some(tz) => tz.parse().map_or_else(|_| Clock::Unknown(tz.to_string()), Clock::Zone),
            None => Clock::Floating,
        }
    }

    /// The one to write an all-day item, or one that is not, as similar to this one as possible.
    fn for_day(self, all_day: bool) -> Self {
        match (self, all_day) {
            (_, true) => Clock::Day,
            (Clock::Day, false) => Clock::Utc,
            (c, false) => c,
        }
    }

    /// What this clock shows at that instant.
    fn show(&self, at: DateTime<Utc>) -> NaiveDateTime {
        match self {
            Clock::Day | Clock::Utc => at.naive_utc(),
            Clock::Floating | Clock::Unknown(_) => at.with_timezone(&Local).naive_local(),
            Clock::Zone(tz) => at.with_timezone(tz).naive_local(),
        }
    }

    fn text(&self, shown: NaiveDateTime) -> String {
        let format = match self {
            Clock::Day => "%Y%m%d",
            Clock::Utc => "%Y%m%dT%H%M%SZ",
            Clock::Floating | Clock::Zone(_) | Clock::Unknown(_) => "%Y%m%dT%H%M%S",
        };
        shown.format(format).to_string()
    }

    /// Line with those dates. `was`: the property it replaces, to keep its other parameters.
    fn line(&self, name: &str, was: Option<&Property>, shown: &[NaiveDateTime]) -> String {
        let own = match self {
            Clock::Day => Some(("VALUE", "DATE")),
            Clock::Zone(tz) => Some(("TZID", tz.name())),
            Clock::Unknown(tz) => Some(("TZID", tz.as_str())),
            Clock::Utc | Clock::Floating => None,
        };
        let others = was.iter().flat_map(|p| &p.params).map(|(k, v)| (k.as_str(), v.as_str()));
        let mut out = name.to_string();
        for (k, v) in own.into_iter().chain(others.filter(|(k, _)| !["VALUE", "TZID"].contains(k)))
        {
            let quote = if v.contains([':', ';', ',']) { "\"" } else { "" };
            out.push_str(&format!(";{k}={quote}{v}{quote}"));
        }
        let values: Vec<String> = shown.iter().map(|s| self.text(*s)).collect();
        format!("{out}:{}", values.join(","))
    }
}

/// Instants of a property that may carry several. `None` if any is not a date (a period).
fn instants(p: &Property) -> Option<Vec<DateTime<Utc>>> {
    p.value
        .split(',')
        .map(|v| parse_time(&Property { value: v.to_string(), ..p.clone() }).map(|(t, _)| t))
        .collect()
}

/// How the times of an event change.
struct Move {
    from: Clock,
    to: Clock,
    /// How much the start moves, as the clock shows it.
    by: Duration,
    old_length: Duration,
    new_length: Duration,
}

impl Move {
    /// The day of the series that was at `at`, as the new clock shows it.
    fn day(&self, at: DateTime<Utc>) -> NaiveDateTime {
        self.from.show(at) + self.by
    }

    /// Moves the dates that point to days of the series, which otherwise would point to none.
    fn days(&self, block: &mut Block, names: &[&str]) {
        for part in &mut block.parts {
            let Part::Line(l) = part else { continue };
            let Some(p) = parse_line(l).filter(|p| names.contains(&p.name.as_str())) else {
                continue;
            };
            if let Some(at) = instants(&p) {
                let shown: Vec<_> = at.into_iter().map(|t| self.day(t)).collect();
                *l = self.to.line(&p.name, Some(&p), &shown);
            }
        }
    }

    /// A day of the series changed on its own. If its time was still that of the series, it
    /// follows it.
    fn exception(&self, block: &mut Block) {
        let time = |n: &str| block.get(n).and_then(|p| parse_time(&p)).map(|(t, _)| t);
        let (day, start, end) = (time("RECURRENCE-ID"), time("DTSTART"), time("DTEND"));
        self.days(block, &["RECURRENCE-ID"]);
        let Some(start) = start.filter(|s| Some(*s) == day) else { return };
        let length = match end {
            Some(e) if e - start != self.old_length && self.from == self.to => e - start,
            _ => self.new_length,
        };
        let shown = self.day(start);
        block.replace(&["DTSTART"], [self.to.line("DTSTART", None, &[shown])]);
        let end = self.to.line("DTEND", None, &[shown + length]);
        block.replace(&["DTEND", "DURATION"], [end]);
    }
}

/// Puts the data of `e` in the event that the server has. `None` if `ics` is not an event.
pub fn update_ics(ics: &str, e: &IcalEvent) -> Option<String> {
    let old = parse_event(ics)?;
    let mut root = Block::read(ics)?;
    let cal = root.calendar();
    let is_main = |b: &Block| b.name == "VEVENT" && b.get("RECURRENCE-ID").is_none();
    let main = cal.blocks().find(|b| is_main(b))?;

    let mut moved = None;
    if (e.start, e.end, e.all_day) != (old.start, old.end, old.all_day) {
        let (start, end) = (main.get("DTSTART")?, main.get("DTEND"));
        let from = Clock::of(&start);
        let to = from.clone().for_day(e.all_day);
        let shown = to.show(e.start);
        // A flight may end in another zone.
        let end_clock = end.as_ref().map(Clock::of).filter(|c| *c != Clock::Day);
        let end_clock = end_clock.unwrap_or_else(|| to.clone()).for_day(e.all_day);
        let end = end_clock.line("DTEND", end.as_ref(), &[end_clock.show(e.end)]);
        main.replace(&["DTSTART"], [to.line("DTSTART", Some(&start), &[shown])]);
        main.replace(&["DTEND", "DURATION"], [end]);
        moved = Some(Move {
            by: shown - from.show(old.start),
            from,
            to,
            old_length: old.end - old.start,
            new_length: e.end - e.start,
        });
    }
    if e.rrule != old.rrule {
        main.replace(&["RRULE"], e.rrule.iter().map(|r| format!("RRULE:{r}")));
    }
    if e.rrule.is_none() && old.rrule.is_some() {
        main.remove(&["RDATE", "EXDATE", "EXRULE"]);
    } else if let Some(m) = &moved {
        m.days(main, &["RDATE", "EXDATE"]);
    }
    if e.summary != old.summary {
        main.set_text("SUMMARY", &e.summary);
    }
    // What says the same in another way goes too: other programs would show the old one.
    if e.location != old.location {
        main.set_text("LOCATION", &e.location);
        main.remove(&["GEO", "X-APPLE-STRUCTURED-LOCATION"]);
    }
    if e.description != old.description {
        main.set_text("DESCRIPTION", &e.description);
        main.remove(&["X-ALT-DESC", "STYLED-DESCRIPTION"]);
    }
    update_alarms(main, e);
    main.stamp();

    // The days changed on their own.
    if e.rrule.is_none() && old.rrule.is_some() {
        cal.parts.retain(|p| !matches!(p, Part::Block(b) if b.name == "VEVENT" && !is_main(b)));
    } else if let Some(m) = &moved {
        cal.blocks().filter(|b| b.name == "VEVENT" && !is_main(b)).for_each(|b| m.exception(b));
    }
    Some(root.write())
}

/// Leaves the notice of `e` as the one that is read from its alarms.
fn update_alarms(main: &mut Block, e: &IcalEvent) {
    let minutes = |p: &Part| match p {
        Part::Block(b) if b.name == "VALARM" => alarm_minutes(&b.props().collect::<Vec<_>>(), e),
        _ => None,
    };
    let now = closest(main.parts.iter().filter_map(minutes).collect());
    let wanted = match e.reminder {
        Reminder::Minutes(m) => Some(i64::from(m)),
        // Neither is written: without alarms, each program does as it is set.
        Reminder::None | Reminder::Default => None,
    };
    if now == wanted.map_or(Reminder::Default, |_| e.reminder) {
        return;
    }
    let Some(wanted) = wanted else {
        main.parts.retain(|p| minutes(p).is_none());
        return;
    };
    // The one shown is changed, with its sound. Those that would be shown instead go away.
    let shown = main.parts.iter().position(|p| minutes(p).is_some_and(|m| closest(vec![m]) == now));
    let mut changed = shown.map(|i| main.parts.remove(i));
    main.parts.retain(|p| minutes(p).is_none_or(|m| closest(vec![m, wanted]) == e.reminder));
    if let Some(Part::Block(alarm)) = &mut changed {
        alarm.replace(&["TRIGGER"], [trigger(wanted)]);
        // Already dismissed, at its old time.
        alarm.remove(&["ACKNOWLEDGED"]);
    }
    main.parts.push(changed.unwrap_or_else(|| {
        let lines = ["ACTION:DISPLAY".into(), format!("DESCRIPTION:{}", escape(&e.summary))];
        let lines = lines.into_iter().chain([trigger(wanted)]);
        Part::Block(Block { name: "VALARM".into(), parts: lines.map(Part::Line).collect() })
    }));
}

/// Puts the data of `t` in the task that the server has. `None` if `ics` is not a task.
pub fn update_todo_ics(ics: &str, t: &IcalTodo) -> Option<String> {
    let old = parse_todo(ics)?;
    let mut root = Block::read(ics)?;
    let cal = root.calendar();
    let main = cal.blocks().find(|b| b.name == "VTODO" && b.get("RECURRENCE-ID").is_none())?;

    if t.summary != old.summary {
        main.set_text("SUMMARY", &t.summary);
    }
    if t.description != old.description {
        main.set_text("DESCRIPTION", &t.description);
        main.remove(&["X-ALT-DESC", "STYLED-DESCRIPTION"]);
    }
    if (t.due, t.all_day) != (old.due, old.all_day) {
        let (start, due) = (main.get("DTSTART"), main.get("DUE"));
        let clock = due.as_ref().or(start.as_ref()).map_or(Clock::Utc, Clock::of);
        let clock = clock.for_day(t.all_day);
        let line = t.due.map(|d| clock.line("DUE", due.as_ref(), &[clock.show(d)]));
        main.replace(&["DUE"], line);
        if let Some(due) = t.due {
            main.remove(&["DURATION"]);
            // It cannot start after it is due, nor one have a time and the other not.
            let wrong =
                |p: &Property| parse_time(p).is_none_or(|(at, day)| day != t.all_day || at > due);
            if let Some(s) = start.filter(wrong) {
                main.replace(&["DTSTART"], [clock.line("DTSTART", Some(&s), &[clock.show(due)])]);
            }
        }
    }
    if t.priority != old.priority {
        let line = (t.priority > 0).then(|| format!("PRIORITY:{}", t.priority.min(9)));
        main.replace(&["PRIORITY"], line);
    }
    if t.status != old.status {
        main.replace(&["STATUS"], [format!("STATUS:{}", t.status.as_ical())]);
    }
    if t.percent != old.percent {
        let line = (t.percent > 0).then(|| format!("PERCENT-COMPLETE:{}", t.percent.min(100)));
        main.replace(&["PERCENT-COMPLETE"], line);
    }
    if t.completed != old.completed {
        let line = t.completed.map(|c| format!("COMPLETED:{}", c.format("%Y%m%dT%H%M%SZ")));
        main.replace(&["COMPLETED"], line);
    }
    if (&t.parent_uid, &t.depends_on) != (&old.parent_uid, &old.depends_on) {
        // Those of other kinds stay.
        main.parts.retain(|p| {
            let Part::Line(l) = p else { return true };
            let Some(p) = parse_line(l).filter(|p| p.name == "RELATED-TO") else { return true };
            let kind = p.param("RELTYPE").unwrap_or("PARENT").to_ascii_uppercase();
            kind != "PARENT" && kind != "DEPENDS-ON"
        });
        let parent = t.parent_uid.iter().map(|u| ("PARENT", u));
        let relations = parent.chain(t.depends_on.iter().map(|u| ("DEPENDS-ON", u)));
        let lines = relations.map(|(k, u)| format!("RELATED-TO;RELTYPE={k}:{}", escape(u)));
        main.replace(&[], lines);
    }
    if t.labels != old.labels {
        let labels: Vec<_> = t.labels.iter().map(|l| escape(l)).collect();
        let line = (!labels.is_empty()).then(|| format!("CATEGORIES:{}", labels.join(",")));
        main.replace(&["CATEGORIES"], line);
    }
    main.stamp();
    Some(root.write())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ical::{to_ics, todo_to_ics};
    use chrono::TimeZone;
    use rustlook_core::TaskStatus;

    /// A weekly meeting made with another program: a day cancelled, one with another room and
    /// another at another time.
    const MEETING: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Otro//ES\r\n\
        BEGIN:VTIMEZONE\r\nTZID:Europe/Madrid\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\n\
        TZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
        BEGIN:VEVENT\r\nUID:r1\r\nDTSTAMP:20260101T000000Z\r\nSEQUENCE:2\r\n\
        DTSTART;TZID=Europe/Madrid:20261005T100000\r\nDTEND;TZID=Europe/Madrid:20261005T110000\r\n\
        RRULE:FREQ=WEEKLY\r\nEXDATE;TZID=Europe/Madrid:20261012T100000,20261109T100000\r\n\
        SUMMARY:Equipo\r\nLOCATION:Sala 1\r\nGEO:40.4;-3.7\r\n\
        DESCRIPTION:Orden del día\r\nX-ALT-DESC;FMTTYPE=text/html:<b>Orden</b>\r\n\
        ORGANIZER;CN=Ana:mailto:ana@example.org\r\n\
        ATTENDEE;CN=\"López, Luis\";PARTSTAT=ACCEPTED:mailto:luis@example.org\r\n\
        ATTACH:https://example.org/acta.pdf\r\nCATEGORIES:Trabajo\r\nCLASS:PRIVATE\r\n\
        BEGIN:VALARM\r\nACTION:AUDIO\r\nTRIGGER:-PT10M\r\nATTACH:Glass\r\nEND:VALARM\r\n\
        BEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER:-P1D\r\nSUMMARY:Equipo\r\nEND:VALARM\r\n\
        END:VEVENT\r\n\
        BEGIN:VEVENT\r\nUID:r1\r\nRECURRENCE-ID;TZID=Europe/Madrid:20261019T100000\r\n\
        DTSTART;TZID=Europe/Madrid:20261019T100000\r\nDTEND;TZID=Europe/Madrid:20261019T110000\r\n\
        SUMMARY:Equipo\r\nLOCATION:Sala 9\r\nEND:VEVENT\r\n\
        BEGIN:VEVENT\r\nUID:r1\r\nRECURRENCE-ID:20261102T090000Z\r\n\
        DTSTART;TZID=Europe/Madrid:20261103T170000\r\nDURATION:PT30M\r\n\
        SUMMARY:Equipo (tarde)\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    /// Without the lines that say when it was changed.
    fn lines(ics: &str) -> Vec<String> {
        let stamp = |l: &String| !["DTSTAMP", "LAST-MODIFIED"].contains(&name_of(l).as_str());
        unfold(ics).into_iter().filter(stamp).collect()
    }

    /// Lines that go away and lines that appear.
    fn diff(before: &str, after: &str) -> (Vec<String>, Vec<String>) {
        let (b, a) = (lines(before), lines(after));
        let missing = |x: &[String], y: &[String]| {
            let mut y = y.to_vec();
            let gone = |l: &&String| match y.iter().position(|o| o == *l) {
                Some(i) => {
                    y.remove(i);
                    false
                }
                None => true,
            };
            x.iter().filter(gone).cloned().collect::<Vec<_>>()
        };
        (missing(&b, &a), missing(&a, &b))
    }

    fn change(ics: &str, f: impl FnOnce(&mut IcalEvent)) -> String {
        let mut e = parse_event(ics).unwrap();
        f(&mut e);
        let out = update_ics(ics, &e).unwrap();
        assert_eq!(parse_event(&out).unwrap(), e, "{out}");
        out
    }

    #[test]
    fn only_what_changes() {
        assert_eq!(lines(&change(MEETING, |_| {})), lines(MEETING));
        let out = change(MEETING, |e| {
            e.summary = "Equipo, nuevo".into();
            e.location = String::new();
            e.description = "Otro".into();
        });
        let (gone, new) = diff(MEETING, &out);
        assert_eq!(
            gone,
            [
                "LOCATION:Sala 1",
                "GEO:40.4;-3.7",
                "DESCRIPTION:Orden del día",
                "X-ALT-DESC;FMTTYPE=text/html:<b>Orden</b>",
                // The same line is in a day changed on its own: the last one counts as missing.
                "SUMMARY:Equipo"
            ]
        );
        assert_eq!(new, ["SUMMARY:Equipo\\, nuevo", "DESCRIPTION:Otro"]);
        assert!(crate::ical::modified(&out) > crate::ical::modified(MEETING));
    }

    #[test]
    fn moving_a_series() {
        // An hour and a half later, and half an hour longer.
        let out = change(MEETING, |e| {
            e.start += Duration::minutes(90);
            e.end += Duration::minutes(120);
        });
        let (_, new) = diff(MEETING, &out);
        assert_eq!(
            new,
            [
                "DTSTART;TZID=Europe/Madrid:20261005T113000",
                "DTEND;TZID=Europe/Madrid:20261005T130000",
                // At the same time on both sides of the clock change.
                "EXDATE;TZID=Europe/Madrid:20261012T113000,20261109T113000",
                "RECURRENCE-ID;TZID=Europe/Madrid:20261019T113000",
                "DTSTART;TZID=Europe/Madrid:20261019T113000",
                "DTEND;TZID=Europe/Madrid:20261019T130000",
                // The one with its own time keeps it.
                "RECURRENCE-ID;TZID=Europe/Madrid:20261102T113000",
            ]
        );

        let all_day = change(MEETING, |e| {
            e.all_day = true;
            e.start = Utc.with_ymd_and_hms(2026, 10, 5, 0, 0, 0).unwrap();
            e.end = e.start + Duration::days(1);
        });
        let (_, new) = diff(MEETING, &all_day);
        assert!(new.contains(&"EXDATE;VALUE=DATE:20261012,20261109".to_string()), "{new:?}");
        assert!(new.contains(&"RECURRENCE-ID;VALUE=DATE:20261102".to_string()), "{new:?}");
        assert!(new.contains(&"DTEND;VALUE=DATE:20261020".to_string()), "{new:?}");
    }

    #[test]
    fn no_longer_a_series() {
        let out = change(MEETING, |e| e.rrule = None);
        assert_eq!(out.matches("BEGIN:VEVENT").count(), 1);
        assert!(!out.contains("EXDATE") && out.contains("ATTENDEE"), "{out}");
        let (gone, new) = diff(
            MEETING,
            &change(MEETING, |e| {
                e.rrule = Some("FREQ=WEEKLY;COUNT=9".into());
            }),
        );
        assert_eq!(
            (gone, new),
            (vec!["RRULE:FREQ=WEEKLY".into()], vec!["RRULE:FREQ=WEEKLY;COUNT=9".into()])
        );
    }

    #[test]
    fn alarms() {
        // The sound and the one by email stay.
        let (gone, new) = diff(MEETING, &change(MEETING, |e| e.reminder = Reminder::Minutes(30)));
        assert_eq!((gone, new), (vec!["TRIGGER:-PT10M".into()], vec!["TRIGGER:-PT30M".into()]));
        let none = change(MEETING, |e| e.reminder = Reminder::Default);
        assert!(!none.contains("AUDIO") && none.contains("ACTION:EMAIL"), "{none}");
        let e = parse_event(MEETING).unwrap();
        let none = update_ics(MEETING, &IcalEvent { reminder: Reminder::None, ..e }).unwrap();
        assert!(!none.contains("AUDIO"));
        let back = change(&none, |e| e.reminder = Reminder::Minutes(5));
        assert!(back.contains("TRIGGER:-PT5M"));

        // With several: only those that would hide the new one go away.
        let two = MEETING.replace(
            "BEGIN:VALARM\r\nACTION:EMAIL",
            "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT60M\r\nEND:VALARM\r\n\
             BEGIN:VALARM\r\nACTION:EMAIL",
        );
        assert!(change(&two, |e| e.reminder = Reminder::Minutes(30)).contains("-PT60M"));
        assert!(!change(&two, |e| e.reminder = Reminder::Minutes(90)).contains("-PT60M"));

        // At a fixed time: it moves along with the event.
        let fixed = MEETING.replace("TRIGGER:-PT10M", "TRIGGER;VALUE=DATE-TIME:20261005T075000Z");
        let out = change(&fixed, |e| {
            e.start += Duration::hours(1);
            e.end += Duration::hours(1);
        });
        assert!(out.contains("TRIGGER:-PT10M"), "{out}");
    }

    #[test]
    fn zones() {
        let event = |times: &str| {
            format!(
                "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:v\r\n{times}END:VEVENT\r\nEND:VCALENDAR\r\n"
            )
        };
        let later = |times: &str| {
            let out = change(&event(times), |e| {
                e.start += Duration::hours(1);
                e.end += Duration::hours(1);
            });
            diff(&event(times), &out).1
        };
        // A flight, a floating time, a zone that only the file knows and a duration.
        assert_eq!(
            later(
                "DTSTART;TZID=Europe/Madrid:20261005T100000\r\nDTEND;TZID=America/New_York:20261005T120000\r\n"
            ),
            [
                "DTSTART;TZID=Europe/Madrid:20261005T110000",
                "DTEND;TZID=America/New_York:20261005T130000"
            ]
        );
        assert_eq!(
            later("DTSTART:20261005T100000\r\nDTEND:20261005T120000\r\n"),
            ["DTSTART:20261005T110000", "DTEND:20261005T130000"]
        );
        assert_eq!(
            later("DTSTART;TZID=\"Romance: X\":20261005T100000\r\nDURATION:PT1H\r\n"),
            [
                "DTSTART;TZID=\"Romance: X\":20261005T110000",
                "DTEND;TZID=\"Romance: X\":20261005T120000"
            ]
        );
    }

    #[test]
    fn not_what_it_should_be() {
        let e = parse_event(MEETING).unwrap();
        assert!(update_ics("hola", &e).is_none());
        assert!(update_ics("BEGIN:VEVENT\nDTSTART:20261005T100000Z\nEND:VEVENT", &e).is_some());
        let todo = "BEGIN:VCALENDAR\nBEGIN:VTODO\nUID:t\nEND:VTODO\nEND:VCALENDAR";
        assert!(update_ics(todo, &e).is_none());
        assert!(update_todo_ics(&to_ics(&e), &parse_todo(todo).unwrap()).is_none());
        // Not closed.
        assert!(update_ics(&MEETING.replace("END:VCALENDAR", ""), &e).is_none());
    }

    #[test]
    fn todos() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:Pintar\r\n\
            DTSTART;TZID=Europe/Madrid:20261001T090000\r\nDUE;TZID=Europe/Madrid:20261005T180000\r\n\
            RELATED-TO:p\r\nRELATED-TO;RELTYPE=SIBLING:x\r\nCATEGORIES:Casa\r\n\
            ATTACH:https://example.org/color.png\r\nX-APPLE-SORT-ORDER:7\r\n\
            BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\n\
            END:VTODO\r\nEND:VCALENDAR\r\n";
        let change = |f: &dyn Fn(&mut IcalTodo)| {
            let mut t = parse_todo(ics).unwrap();
            f(&mut t);
            let out = update_todo_ics(ics, &t).unwrap();
            assert_eq!(parse_todo(&out).unwrap(), t, "{out}");
            diff(ics, &out)
        };
        assert_eq!(change(&|_| {}), (vec![], vec![]));
        let (gone, new) = change(&|t| {
            t.status = TaskStatus::Completed;
            t.percent = 100;
            t.completed = Some(Utc.with_ymd_and_hms(2026, 10, 3, 8, 0, 0).unwrap());
            t.priority = 1;
            t.depends_on = vec!["a".into()];
            t.labels.push("Obra".into());
        });
        assert_eq!(gone, ["RELATED-TO:p", "CATEGORIES:Casa"]);
        assert_eq!(new.len(), 7, "{new:?}");
        let (gone, new) = change(&|t| t.due = t.due.map(|d| d - Duration::days(10)));
        assert_eq!(gone.len(), 2);
        // It cannot start after it is due.
        let at = "TZID=Europe/Madrid:20260925T180000";
        assert_eq!(new, [format!("DTSTART;{at}"), format!("DUE;{at}")]);
        let (gone, _) = change(&|t| t.due = None);
        assert_eq!(gone, ["DUE;TZID=Europe/Madrid:20261005T180000"]);
        // Everything is there from the start in one of its own.
        let t = parse_todo(ics).unwrap();
        let own = todo_to_ics(&t);
        assert_eq!(lines(&update_todo_ics(&own, &t).unwrap()), lines(&own));
    }
}
