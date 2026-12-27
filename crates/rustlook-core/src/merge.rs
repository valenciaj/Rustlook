// SPDX-License-Identifier: GPL-3.0-or-later
//! Three-way merge of an event, task or contact changed both here and on the server.
//!
//! It works on the JSON of the items, field by field: a field changed on one side only takes that
//! side's value. If both changed it to different values, it is a clash: one is used and the
//! caller keeps the other. A field added to the models later is merged without touching this.

use chrono::{DateTime, Datelike, Utc};
use rustlook_i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// Which version is used when both sides changed the same. The other one is never lost: it waits
/// to be reviewed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConflictPolicy {
    /// The last change made.
    #[default]
    Newest,
    /// The one from this computer.
    Local,
    /// The one from the server.
    Server,
}

impl ConflictPolicy {
    pub const ALL: [ConflictPolicy; 3] =
        [ConflictPolicy::Newest, ConflictPolicy::Local, ConflictPolicy::Server];

    pub fn label(self) -> &'static str {
        match self {
            ConflictPolicy::Newest => tr("The most recent change"),
            ConflictPolicy::Local => tr("The one from this computer"),
            ConflictPolicy::Server => tr("The one from the server"),
        }
    }

    /// Is the version from this computer used? Without the time of either change, it is.
    pub fn prefers_local(self, here: Option<DateTime<Utc>>, server: Option<DateTime<Utc>>) -> bool {
        match self {
            ConflictPolicy::Newest => match (here, server) {
                (Some(h), Some(s)) => h >= s,
                _ => true,
            },
            ConflictPolicy::Local => true,
            ConflictPolicy::Server => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Event,
    Task,
    Contact,
}

/// A clash waiting to be reviewed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncConflict {
    pub id: i64,
    pub kind: ItemKind,
    /// Id of the event, task or contact.
    pub item_id: i64,
    /// Its title or name.
    pub title: String,
    pub fields: Vec<ConflictField>,
    /// The version in use is the one from this computer.
    pub kept_local: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConflictField {
    /// As in the JSON of the item (`summary`, `start`...).
    pub name: String,
    pub used: Value,
    pub other: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Merged {
    pub value: Value,
    /// Fields that both sides changed to different values.
    pub clashes: Vec<String>,
}

/// Where the item is, not what it says: always as on the server.
const IDENTITY: [&str; 3] = ["calendar_id", "address_book_id", "uid"];

/// Fields that only make sense together: the time of one side with the recurrence of the other
/// could be an appointment nobody made.
fn units(kind: ItemKind) -> &'static [&'static [&'static str]] {
    match kind {
        ItemKind::Event => &[&["start", "end", "all_day", "rrule"]],
        ItemKind::Task => &[&["due", "all_day"], &["status", "percent", "completed"]],
        ItemKind::Contact => &[],
    }
}

/// Merges `local` and `remote`, which come from `base`. Without a base only the differences are
/// known: whatever one side lacks is taken from the other, and the rest are clashes.
/// `prefer_local` says which side is used in a clash.
pub fn merge(
    kind: ItemKind,
    base: Option<&Value>,
    local: &Value,
    remote: &Value,
    prefer_local: bool,
) -> Merged {
    let empty = Map::new();
    let object = |v: &'_ Value| v.as_object().cloned().unwrap_or_default();
    let (local, mut remote) = (object(local), object(remote));
    let base = base.and_then(Value::as_object);

    // CalDAV cannot say "do not notify": a server without notice has not removed that.
    if kind == ItemKind::Event
        && remote.get("reminder") == Some(&json!("default"))
        && base.unwrap_or(&local).get("reminder") == Some(&json!("none"))
    {
        remote.insert("reminder".into(), json!("none"));
    }

    let mut out = remote.clone();
    let mut clashes = Vec::new();
    let names: BTreeSet<&String> = local.keys().chain(remote.keys()).collect();
    let mut done: BTreeSet<&str> = IDENTITY.into();
    for name in names {
        if done.contains(name.as_str()) {
            continue;
        }
        let single = [name.as_str()];
        let unit = units(kind).iter().find(|u| u.contains(&name.as_str()));
        let unit: &[&str] = unit.copied().unwrap_or(&single);
        done.extend(unit);

        let same = |a: &Map<String, Value>, b: &Map<String, Value>| {
            unit.iter().all(|f| canonical(a, f) == canonical(b, f))
        };
        if same(&local, &remote) {
            continue;
        }
        // A base from an older version may lack a new field.
        let known = base.filter(|b| unit.iter().all(|f| b.contains_key(*f)));
        if known.is_some_and(|b| same(b, &local)) {
            continue;
        }
        let mut take_local = known.is_some_and(|b| same(b, &remote));
        if !take_local {
            let lists = (list(&local, name), list(&remote, name));
            if let (Some(l), Some(r)) = lists {
                let b = list(known.unwrap_or(&empty), name).unwrap_or_default();
                out.insert(name.clone(), json!(merge_lists(&b, &l, &r)));
                continue;
            }
            let blank = |m: &Map<String, Value>| unit.iter().all(|f| is_blank(m.get(*f)));
            take_local = match known {
                None if blank(&local) => false,
                None if blank(&remote) => true,
                _ => {
                    clashes.extend(unit.iter().map(|f| f.to_string()));
                    prefer_local
                }
            };
        }
        if take_local {
            for f in unit {
                out.insert(f.to_string(), local.get(*f).cloned().unwrap_or(Value::Null));
            }
        }
    }
    Merged { value: Value::Object(out), clashes }
}

/// Do they say the same? Where they are (calendar, UID) does not count.
pub fn same_content(a: &Value, b: &Value) -> bool {
    let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else { return a == b };
    a.keys()
        .chain(b.keys())
        .filter(|k| !IDENTITY.contains(&k.as_str()))
        .all(|k| canonical(a, k) == canonical(b, k))
}

/// The item of `form`, which was opened as `original`, on top of what it is now: a sync may have
/// changed it while the form was open.
pub fn rebase(kind: ItemKind, original: &Value, form: &Value, current: &Value) -> Value {
    let mut out = merge(kind, Some(original), form, current, true).value;
    for k in IDENTITY {
        if let (Some(f), Some(o)) = (form.get(k), out.as_object_mut())
            && form.get(k) != original.get(k)
        {
            o.insert(k.into(), f.clone());
        }
    }
    out
}

fn is_blank(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty() || s == "default",
        Some(Value::Array(a)) => a.is_empty(),
        _ => false,
    }
}

/// Value to compare: servers change spaces and line endings, and write recurrences their way.
fn canonical(m: &Map<String, Value>, field: &str) -> Value {
    match m.get(field) {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(s)) if field == "rrule" => {
            let start = m.get("start").and_then(Value::as_str).and_then(|s| s.parse().ok());
            json!(canonical_rrule(s, start))
        }
        Some(Value::String(s)) => {
            json!(s.trim().lines().map(str::trim).collect::<Vec<_>>().join("\n"))
        }
        Some(Value::Array(a)) => a.iter().map(entry).collect(),
        Some(v) => v.clone(),
    }
}

/// Parts in order, with what the start already implies written out.
fn canonical_rrule(rule: &str, start: Option<DateTime<Utc>>) -> String {
    let mut parts: std::collections::BTreeMap<String, String> = rule
        .to_ascii_uppercase()
        .split(';')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    parts.remove("WKST");
    if parts.get("INTERVAL").is_some_and(|i| i == "1") {
        parts.remove("INTERVAL");
    }
    if let Some(day) = parts.get_mut("UNTIL") {
        *day = day.chars().take(8).collect();
    }
    if let Some(days) = parts.get_mut("BYDAY") {
        let mut v: Vec<&str> = days.split(',').collect();
        v.sort_unstable();
        *days = v.join(",");
    }
    if let Some(start) = start {
        let freq = parts.get("FREQ").cloned().unwrap_or_default();
        let by_day = parts.contains_key("BYDAY");
        let mut implied = |k: &str, v: String| {
            parts.entry(k.into()).or_insert(v);
        };
        if freq == "WEEKLY" {
            let names = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
            implied("BYDAY", names[start.weekday().num_days_from_monday() as usize].into());
        }
        if freq == "YEARLY" {
            implied("BYMONTH", start.month().to_string());
        }
        if (freq == "MONTHLY" || freq == "YEARLY") && !by_day {
            implied("BYMONTHDAY", start.day().to_string());
        }
    }
    parts.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(";")
}

/// Entry of a list to compare: an address in capitals or a phone without spaces is the same.
fn entry(v: &Value) -> Value {
    match v {
        Value::String(s) => {
            json!(s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase())
        }
        v => v.clone(),
    }
}

fn list(m: &Map<String, Value>, field: &str) -> Option<Vec<Value>> {
    m.get(field)?.as_array().cloned()
}

/// What was added on either side stays and what was removed on either side goes.
fn merge_lists(base: &[Value], local: &[Value], remote: &[Value]) -> Vec<Value> {
    let has = |l: &[Value], v: &Value| l.iter().any(|x| entry(x) == entry(v));
    let mut out: Vec<Value> =
        remote.iter().filter(|v| has(local, v) || !has(base, v)).cloned().collect();
    for v in local {
        if !has(base, v) && !has(&out, v) {
            out.push(v.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event() -> Value {
        json!({"calendar_id": 1, "uid": "u", "summary": "Reunión", "description": "",
            "location": "Sala 1", "start": "2026-12-15T09:00:00Z", "end": "2026-12-15T10:00:00Z",
            "all_day": false, "rrule": null, "reminder": "default"})
    }

    fn with(v: &Value, changes: Value) -> Value {
        let mut v = v.clone();
        for (k, c) in changes.as_object().unwrap() {
            v[k] = c.clone();
        }
        v
    }

    #[test]
    fn different_fields_are_combined() {
        let base = event();
        let local = with(&base, json!({"location": "Sala 2"}));
        let remote = with(&base, json!({"summary": "Revisión", "uid": "srv"}));
        let m = merge(ItemKind::Event, Some(&base), &local, &remote, true);
        assert!(m.clashes.is_empty());
        assert_eq!(
            m.value,
            with(&base, json!({"location": "Sala 2", "summary": "Revisión", "uid": "srv"}))
        );
        // The same change on both sides, or only spaces, is not a clash.
        let spaced = with(&base, json!({"summary": "Revisión ", "description": "\r\n"}));
        let m = merge(ItemKind::Event, Some(&base), &spaced, &remote, true);
        assert_eq!((m.value, m.clashes.len()), (remote, 0));
    }

    #[test]
    fn the_same_field_clashes() {
        let base = event();
        let local = with(&base, json!({"summary": "Aquí", "location": "Sala 2"}));
        let remote = with(&base, json!({"summary": "Servidor"}));
        for (prefer, summary) in [(true, "Aquí"), (false, "Servidor")] {
            let m = merge(ItemKind::Event, Some(&base), &local, &remote, prefer);
            assert_eq!(m.clashes, ["summary"]);
            // What does not clash is combined anyway.
            assert_eq!(m.value, with(&local, json!({"summary": summary})));
        }
    }

    #[test]
    fn time_and_recurrence_go_together() {
        let base = event();
        let local = with(&base, json!({"start": "2026-12-15T08:00:00Z"}));
        let remote = with(&base, json!({"rrule": "FREQ=DAILY"}));
        let m = merge(ItemKind::Event, Some(&base), &local, &remote, false);
        assert_eq!(m.clashes, ["start", "end", "all_day", "rrule"]);
        assert_eq!(m.value, remote);
        // Graph writes out the day of the week: that is not a change.
        let base = with(&base, json!({"rrule": "FREQ=WEEKLY"}));
        let local = with(&base, json!({"start": "2026-12-15T08:00:00Z"}));
        let remote = with(&base, json!({"rrule": "FREQ=WEEKLY;BYDAY=TU;INTERVAL=1"}));
        let m = merge(ItemKind::Event, Some(&base), &local, &remote, false);
        assert_eq!((m.value, m.clashes.len()), (local, 0));
    }

    #[test]
    fn do_not_notify_survives() {
        let base = with(&event(), json!({"reminder": "none"}));
        let local = with(&base, json!({"summary": "Otra"}));
        let m = merge(ItemKind::Event, Some(&base), &local, &event(), true);
        assert_eq!(m.value, local);
    }

    #[test]
    fn lists_are_merged_by_entry() {
        let c = |emails: &[&str], phones: &[&str]| json!({"uid": "c", "full_name": "Ana", "emails": emails, "phones": phones});
        let base = c(&["a@x.es", "b@x.es"], &["600 1"]);
        let local = c(&["a@x.es", "c@x.es"], &["6001", "7002"]);
        let remote = c(&["A@x.es", "b@x.es", "d@x.es"], &["600 1"]);
        let m = merge(ItemKind::Contact, Some(&base), &local, &remote, true);
        assert_eq!(m.value["emails"], json!(["A@x.es", "d@x.es", "c@x.es"]));
        assert_eq!(m.value["phones"], json!(["6001", "7002"]));
        assert!(m.clashes.is_empty());
    }

    #[test]
    fn without_a_base() {
        let local =
            json!({"full_name": "Ana", "emails": ["a@x.es"], "notes": "", "organization": "X"});
        let remote =
            json!({"full_name": "Ana G.", "emails": ["b@x.es"], "notes": "n", "organization": ""});
        let m = merge(ItemKind::Contact, None, &local, &remote, true);
        assert_eq!(m.clashes, ["full_name"]);
        assert_eq!(
            m.value,
            json!({"full_name": "Ana", "emails": ["b@x.es", "a@x.es"], "notes": "n",
                "organization": "X"})
        );
    }

    #[test]
    fn a_form_open_during_a_sync() {
        let original = event();
        let form = with(&original, json!({"summary": "Nueva", "calendar_id": 2}));
        let current = with(&original, json!({"location": "Sala 3"}));
        let r = rebase(ItemKind::Event, &original, &form, &current);
        assert_eq!(r, with(&form, json!({"location": "Sala 3"})));
    }

    #[test]
    fn which_version_is_used() {
        let t = |s: &str| Some(s.parse::<DateTime<Utc>>().unwrap());
        let (old, new) = (t("2026-12-01T00:00:00Z"), t("2026-12-02T00:00:00Z"));
        assert!(ConflictPolicy::Newest.prefers_local(new, old));
        assert!(!ConflictPolicy::Newest.prefers_local(old, new));
        assert!(ConflictPolicy::Newest.prefers_local(old, None));
        assert!(ConflictPolicy::Local.prefers_local(old, new));
        assert!(!ConflictPolicy::Server.prefers_local(new, old));
    }
}
