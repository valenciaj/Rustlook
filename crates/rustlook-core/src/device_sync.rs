// SPDX-License-Identifier: GPL-3.0-or-later
//! Merging what several devices of the same person have changed on their own (settings, rules,
//! templates...).
//!
//! There is no server to decide: each device publishes everything it knows and merges what the
//! others publish. Merging gives the same result in any order, so all of them end up the same.
//! Each field carries the time of its last change and the newest one wins. `seen` tells a change
//! made after reading another one from two made without knowing about each other.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Time of what a device already had when it joined the others: it loses to any change.
pub const INITIAL: i64 = 1;

/// Milliseconds after which a deletion is forgotten. A device that has been off for longer may
/// bring back what the others deleted.
pub const KEEP_DELETED_MS: i64 = 400 * 24 * 60 * 60 * 1000;

/// Newest change of each device, in milliseconds.
type Seen = BTreeMap<String, i64>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    #[serde(rename = "v")]
    pub value: Value,
    #[serde(rename = "t")]
    pub time: i64,
    /// Device that made the change.
    #[serde(rename = "d")]
    pub device: String,
}

impl Field {
    fn known_by(&self, seen: &Seen) -> bool {
        self.time <= INITIAL || seen.get(&self.device).is_some_and(|t| *t >= self.time)
    }

    /// Order in which changes win; the value only breaks ties, so that all devices agree.
    fn rank(&self) -> (i64, &str, String) {
        (self.time, &self.device, self.value.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deletion {
    #[serde(rename = "t")]
    pub time: i64,
    /// Changes that the device knew about when it deleted the item.
    #[serde(rename = "s")]
    seen: Seen,
}

/// An item (a rule, a setting...) with the history needed to merge it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    #[serde(rename = "f", default)]
    pub fields: BTreeMap<String, Field>,
    #[serde(rename = "s", default)]
    seen: Seen,
    #[serde(rename = "x", default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<Deletion>,
}

/// A change that lost to another one from a device that did not know about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Lost {
    pub field: String,
    pub change: Field,
}

impl Record {
    pub fn is_deleted(&self) -> bool {
        self.fields.is_empty()
    }

    pub fn values(&self) -> BTreeMap<String, Value> {
        self.fields.iter().map(|(k, f)| (k.clone(), f.value.clone())).collect()
    }

    /// Time for a change made now: always later than what it replaces, even if the clock of the
    /// other device is ahead.
    fn next_time(&self, now: i64) -> i64 {
        let fields = self.fields.values().map(|f| f.time);
        let all =
            fields.chain(self.seen.values().copied()).chain(self.deleted.as_ref().map(|d| d.time));
        all.max().map_or(now, |last| now.max(last + 1))
    }

    /// Notes down fields changed on this device. `time`: `None` for now, or [`INITIAL`].
    pub fn change(
        &mut self,
        device: &str,
        now: i64,
        initial: bool,
        values: impl IntoIterator<Item = (String, Value)>,
    ) {
        let time = if initial { INITIAL } else { self.next_time(now) };
        for (name, value) in values {
            self.fields.insert(name, Field { value, time, device: device.into() });
        }
        if !initial {
            self.seen.insert(device.into(), time);
            self.deleted = None;
        }
    }

    pub fn delete(&mut self, device: &str, now: i64) {
        let time = self.next_time(now);
        self.seen.insert(device.into(), time);
        self.deleted = Some(Deletion { time, seen: self.seen.clone() });
        self.fields.clear();
    }

    /// Whether it was deleted so long ago that nobody needs to know.
    pub fn expired(&self, now: i64) -> bool {
        self.is_deleted() && self.deleted.as_ref().is_none_or(|d| d.time < now - KEEP_DELETED_MS)
    }

    /// Merges the same item from another device. A deletion only holds if whoever deleted it knew
    /// about every change; otherwise the change wins. With `keep_initial`, what a device had when
    /// it joined also wins over a deletion.
    pub fn merge(&mut self, other: &Record, keep_initial: bool) -> Vec<Lost> {
        let mut lost = Vec::new();
        for (name, theirs) in &other.fields {
            let Some(ours) = self.fields.get(name) else {
                self.fields.insert(name.clone(), theirs.clone());
                continue;
            };
            if ours == theirs {
                continue;
            }
            let (winner, loser) =
                if theirs.rank() > ours.rank() { (theirs, ours) } else { (ours, theirs) };
            // What a device had when it joined was never read by whoever has the other value.
            let apart = ours.value != theirs.value
                && (loser.time <= INITIAL
                    || !ours.known_by(&other.seen) && !theirs.known_by(&self.seen));
            if apart {
                lost.push(Lost { field: name.clone(), change: loser.clone() });
            }
            let winner = winner.clone();
            self.fields.insert(name.clone(), winner);
        }
        for (device, time) in &other.seen {
            let t = self.seen.entry(device.clone()).or_insert(*time);
            *t = (*t).max(*time);
        }
        // Both deletions together know what each of them knew.
        self.deleted = match (self.deleted.take(), other.deleted.clone()) {
            (Some(mut a), Some(b)) => {
                a.time = a.time.max(b.time);
                for (device, time) in b.seen {
                    let t = a.seen.entry(device).or_insert(time);
                    *t = (*t).max(time);
                }
                Some(a)
            }
            (a, b) => a.or(b),
        };
        if let Some(d) = &self.deleted {
            let holds = self
                .fields
                .values()
                .all(|f| f.known_by(&d.seen) && !(keep_initial && f.time <= INITIAL));
            if holds {
                self.fields.clear();
                lost.clear();
            } else {
                self.deleted = None;
            }
        }
        lost
    }
}

/// Lists whose entries are merged one by one instead of the whole list at once.
const WORDS: &str = "spelling/words";
/// Tables whose keys the user chooses.
const SHORTCUTS: &str = "keyboard/shortcuts";

/// Settings that belong to each device: how it is reached, its programs and folders,
/// credentials, and what was on screen last.
const OWN: &[&str] = &[
    "api",
    "backup",
    "oauth",
    "storage",
    "device_sync",
    "background/explain",
    "calendar/view",
    "import/readpst",
    "view/folders_width",
    "view/list_width",
    "view/list_height",
];

fn is_own(path: &str) -> bool {
    OWN.iter().any(|p| path.strip_prefix(p).is_some_and(|r| r.is_empty() || r.starts_with('/')))
}

fn flatten(v: &Value, path: &str, out: &mut BTreeMap<String, Value>) {
    let join = |k: &str| if path.is_empty() { k.to_string() } else { format!("{path}/{k}") };
    match v {
        Value::Object(m) => m.iter().for_each(|(k, v)| flatten(v, &join(k), out)),
        Value::Array(words) if path == WORDS => {
            for w in words.iter().filter_map(Value::as_str) {
                out.insert(join(w), Value::Bool(true));
            }
        }
        v => {
            out.insert(path.into(), v.clone());
        }
    }
}

/// Every setting by its path (`mail/idle`), except the ones of each device.
pub fn settings_by_path(c: &crate::config::Config) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    flatten(&serde_json::to_value(c).unwrap_or_default(), "", &mut out);
    out.retain(|path, _| !is_own(path));
    out
}

fn with_setting(c: &crate::config::Config, path: &str, value: Option<&Value>) -> Option<Value> {
    let mut all = serde_json::to_value(c).ok()?;
    if let Some(word) = path.strip_prefix(WORDS).and_then(|w| w.strip_prefix('/')) {
        let words = all.get_mut("spelling")?.get_mut("words")?.as_array_mut()?;
        words.retain(|w| w != word);
        if value.is_some() {
            words.push(word.into());
        }
        return Some(all);
    }
    if let Some(command) = path.strip_prefix(SHORTCUTS).and_then(|w| w.strip_prefix('/')) {
        let keys = all.get_mut("keyboard")?.get_mut("shortcuts")?.as_object_mut()?;
        match value {
            Some(v) => keys.insert(command.into(), v.clone()),
            None => keys.remove(command),
        };
        return Some(all);
    }
    let mut at = &mut all;
    for key in path.split('/') {
        at = at.get_mut(key)?;
    }
    *at = value?.clone();
    Some(all)
}

/// Puts these settings in `c`. Those that this version does not know, or that belong to each
/// device, are ignored.
pub fn apply_settings(
    c: &crate::config::Config,
    changes: &BTreeMap<String, Option<Value>>,
) -> crate::config::Config {
    let mut out = c.clone();
    for (path, value) in changes.iter().filter(|(p, _)| !is_own(p)) {
        let new = with_setting(&out, path, value.as_ref());
        // One at a time: a value from a newer version must not spoil the rest.
        if let Some(new) = new.and_then(|v| serde_json::from_value(v).ok()) {
            out = new;
        }
    }
    out
}

/// What was changed from `old` to `new`, put on `current`, which may have changed meanwhile.
pub fn rebase_settings(
    old: &crate::config::Config,
    new: &crate::config::Config,
    current: &crate::config::Config,
) -> crate::config::Config {
    let (before, after) = (settings_by_path(old), settings_by_path(new));
    let mut changes: BTreeMap<String, Option<Value>> = BTreeMap::new();
    for (path, value) in &after {
        if before.get(path) != Some(value) {
            changes.insert(path.clone(), Some(value.clone()));
        }
    }
    for path in before.keys().filter(|p| !after.contains_key(*p)) {
        changes.insert(path.clone(), None);
    }
    let mut out = apply_settings(current, &changes);
    // These never come from another device, so nobody else has changed them.
    out.api = new.api.clone();
    out.backup = new.backup.clone();
    out.oauth = new.oauth.clone();
    out.storage = new.storage.clone();
    out.import.readpst = new.import.readpst.clone();
    out.background.explain = new.background.explain;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Theme};
    use serde_json::json;

    fn values(list: &[(&str, &str)]) -> Vec<(String, Value)> {
        list.iter().map(|(k, v)| (k.to_string(), json!(v))).collect()
    }

    fn record(device: &str, now: i64, list: &[(&str, &str)]) -> Record {
        let mut r = Record::default();
        r.change(device, now, false, values(list));
        r
    }

    /// Merges both ways and checks that the result is the same.
    fn merged(a: &Record, b: &Record) -> (Record, Vec<Lost>) {
        let (mut x, mut y) = (a.clone(), b.clone());
        let (lost, other) = (x.merge(b, true), y.merge(a, true));
        assert_eq!((&x, &lost), (&y, &other));
        // Again changes nothing.
        let again = x.clone();
        for other in [a, b] {
            // Only what came with a device that joined is told again.
            assert!(x.merge(other, true).iter().all(|l| l.change.time <= INITIAL));
        }
        assert_eq!(x, again);
        (x, lost)
    }

    #[test]
    fn different_fields_are_joined_and_the_newest_wins() {
        let base = record("a", 100, &[("name", "x"), ("body", "x")]);
        let (mut a, mut b) = (base.clone(), base.clone());
        a.change("a", 200, false, values(&[("name", "A")]));
        b.change("b", 300, false, values(&[("body", "B")]));
        let (r, lost) = merged(&a, &b);
        assert_eq!(r.values(), values(&[("name", "A"), ("body", "B")]).into_iter().collect());
        assert!(lost.is_empty());

        // The same field on both, without knowing about each other.
        b.change("b", 400, false, values(&[("name", "B")]));
        let (r, lost) = merged(&a, &b);
        assert_eq!(r.fields["name"].value, "B");
        assert_eq!((lost.len(), &lost[0].change.value), (1, &json!("A")));

        // Changed again after having seen it: nothing is lost.
        let mut c = r.clone();
        c.change("c", 500, false, values(&[("name", "C")]));
        assert_eq!(merged(&c, &a).1, vec![]);
        assert_eq!(merged(&c, &b).1, vec![]);
    }

    #[test]
    fn a_late_clock_does_not_block_changes() {
        let mut r = record("a", 9_000_000, &[("name", "x")]);
        let before = r.clone();
        r.change("b", 100, false, values(&[("name", "y")]));
        assert_eq!(merged(&r, &before).0.fields["name"].value, "y");
    }

    #[test]
    fn deleting_and_editing() {
        let base = record("a", 100, &[("name", "x"), ("body", "x")]);
        let (mut deleted, mut edited) = (base.clone(), base.clone());
        deleted.delete("a", 300);
        assert!(merged(&deleted, &base).0.is_deleted());
        // The change was not known when deleting: it is kept, whole.
        edited.change("b", 200, false, values(&[("name", "B")]));
        let (r, _) = merged(&deleted, &edited);
        assert_eq!(r.values(), values(&[("name", "B"), ("body", "x")]).into_iter().collect());
        // Deleting after knowing it does hold.
        let mut again = r.clone();
        again.delete("a", 400);
        assert!(merged(&again, &edited).0.is_deleted());
        // Created again with the same key.
        let mut new = again.clone();
        new.change("b", 500, false, values(&[("name", "N"), ("body", "N")]));
        assert!(!merged(&new, &again).0.is_deleted());

        assert!(!again.expired(400 + KEEP_DELETED_MS));
        assert!(again.expired(402 + KEEP_DELETED_MS));
    }

    #[test]
    fn what_a_new_device_brings() {
        let group = record("a", 100, &[("name", "x")]);
        let mut joins = Record::default();
        joins.change("b", 900, true, values(&[("name", "y"), ("extra", "z")]));
        let (r, lost) = merged(&group, &joins);
        assert_eq!(r.values(), values(&[("name", "x"), ("extra", "z")]).into_iter().collect());
        assert_eq!((lost.len(), &lost[0].change.value), (1, &json!("y")));

        let mut gone = record("a", 100, &[("name", "x")]);
        gone.delete("a", 200);
        let (mut keep, mut drop) = (gone.clone(), gone.clone());
        keep.merge(&joins, true);
        drop.merge(&joins, false);
        assert!(!keep.is_deleted() && drop.is_deleted());
    }

    #[test]
    fn settings_travel_except_those_of_each_device() {
        let mut c = Config::default();
        c.appearance.theme = Theme::Dark;
        c.spelling.words = vec!["Rustlook".into(), "y/o".into()];
        c.keyboard.shortcuts.insert("mail-reply".into(), "<Control>r".into());
        c.api.port = 1;
        c.storage.bucket = "mine".into();
        c.view.list_width = 500;
        let all = settings_by_path(&c);
        assert_eq!(all["appearance/theme"], "dark");
        assert!(all.contains_key("spelling/words/y/o"));
        assert!(!all.keys().any(|k| k.starts_with("api/") || k.starts_with("storage/")));

        let mut changes: BTreeMap<_, _> = all.into_iter().map(|(k, v)| (k, Some(v))).collect();
        changes.insert("api/port".into(), Some(json!(2)));
        changes.insert("mail/future".into(), Some(json!(true)));
        changes.insert("view/layout".into(), Some(json!("hologram")));
        let mut other = Config::default();
        other.spelling.words = vec!["mía".into()];
        let got = apply_settings(&other, &changes);
        assert_eq!(
            (got.appearance.theme, &got.api, &got.storage),
            (Theme::Dark, &other.api, &other.storage)
        );
        assert_eq!(got.view, other.view);
        assert_eq!(got.spelling.words, ["mía", "Rustlook", "y/o"]);
        assert_eq!(got.keyboard, c.keyboard);
        let gone = BTreeMap::from([
            ("spelling/words/y/o".to_string(), None),
            ("keyboard/shortcuts/mail-reply".to_string(), None),
        ]);
        let got = apply_settings(&got, &gone);
        assert_eq!(got.spelling.words, ["mía", "Rustlook"]);
        assert!(got.keyboard.shortcuts.is_empty());
    }

    #[test]
    fn a_form_does_not_undo_what_arrived_meanwhile() {
        let old = Config::default();
        let (mut new, mut current) = (old.clone(), old.clone());
        new.mail.idle = false;
        new.api.port = 7;
        current.appearance.theme = Theme::Dark;
        current.device_sync.enabled = true;
        let c = rebase_settings(&old, &new, &current);
        assert_eq!((c.mail.idle, c.api.port, c.appearance.theme), (false, 7, Theme::Dark));
        assert!(c.device_sync.enabled);
    }
}
