// SPDX-License-Identifier: GPL-3.0-or-later
//! Contacts that look like the same person, and how several become one.

use crate::{Contact, CustomField, NewContact};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Why two contacts look like the same person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateReason {
    Email,
    Name,
    Phone,
}

/// Contacts that look like the same person, in the order they were given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateSet {
    pub contact_ids: Vec<i64>,
    pub reasons: Vec<DuplicateReason>,
}

/// Result of merging contacts, before or after doing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merged {
    pub contact: NewContact,
    /// Names and organisations of the others, which do not fit in the result.
    pub discarded: Vec<String>,
}

/// Lowercase and without the accents of the languages of western Europe.
fn plain(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Words of a name in alphabetical order: "Pérez, Ana" and "Ana Pérez" are the same.
fn words(name: &str) -> Vec<String> {
    let mut w: Vec<String> = plain(name)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    w.sort();
    w
}

/// Digits that identify a phone: without the country prefix, which is not always written.
fn phone_key(phone: &str) -> Option<String> {
    let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
    // Shorter ones are extensions or service numbers.
    (digits.len() >= 9).then(|| digits[digits.len() - 9..].to_string())
}

/// Sets of contacts that look like the same person: they share an address, a name of two or more
/// words, or a phone if the names do not contradict each other. `different` has the pairs that
/// the user said are not the same person.
pub fn find_duplicates(contacts: &[Contact], different: &HashSet<(i64, i64)>) -> Vec<DuplicateSet> {
    let names: Vec<Vec<String>> = contacts.iter().map(|c| words(&c.contact.full_name)).collect();
    let mut keys: HashMap<(DuplicateReason, String), Vec<usize>> = HashMap::new();
    for (i, c) in contacts.iter().enumerate() {
        let c = &c.contact;
        let emails = c.emails.iter().map(|e| (DuplicateReason::Email, e.trim().to_lowercase()));
        let phones = c.phones.iter().filter_map(|p| Some((DuplicateReason::Phone, phone_key(p)?)));
        let name = (names[i].len() > 1).then(|| (DuplicateReason::Name, names[i].join(" ")));
        let all: HashSet<_> = emails.chain(phones).chain(name).collect();
        for key in all.into_iter().filter(|k| !k.1.is_empty()) {
            keys.entry(key).or_default().push(i);
        }
    }
    // A company's switchboard is in the cards of many people.
    let compatible = |a: usize, b: usize| {
        names[a].is_empty() || names[b].is_empty() || names[a].iter().any(|w| names[b].contains(w))
    };
    let mut parent: Vec<usize> = (0..contacts.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut links = Vec::new();
    for ((reason, _), who) in &keys {
        for (n, &a) in who.iter().enumerate() {
            for &b in &who[n + 1..] {
                let (x, y) = (contacts[a].id, contacts[b].id);
                if different.contains(&(x.min(y), x.max(y)))
                    || (*reason == DuplicateReason::Phone && !compatible(a, b))
                {
                    continue;
                }
                let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
                parent[ra.max(rb)] = ra.min(rb);
                links.push((a, *reason));
            }
        }
    }
    let mut sets: HashMap<usize, DuplicateSet> = HashMap::new();
    for (i, c) in contacts.iter().enumerate() {
        sets.entry(root(&mut parent, i))
            .or_insert_with(|| DuplicateSet { contact_ids: vec![], reasons: vec![] })
            .contact_ids
            .push(c.id);
    }
    for (i, reason) in links {
        if let Some(s) = sets.get_mut(&root(&mut parent, i))
            && !s.reasons.contains(&reason)
        {
            s.reasons.push(reason);
        }
    }
    let mut out: Vec<(usize, DuplicateSet)> =
        sets.into_iter().filter(|(_, s)| s.contact_ids.len() > 1).collect();
    out.sort_by_key(|(first, _)| *first);
    out.into_iter()
        .map(|(_, mut s)| {
            s.reasons.sort();
            s
        })
        .collect()
}

/// Joins `others` into `keep`: its name and organisation win, and everything else is added up.
pub fn merge_contacts(keep: &NewContact, others: &[NewContact]) -> Merged {
    let mut c = keep.clone();
    let mut discarded: Vec<String> = Vec::new();
    for o in others {
        for (mine, theirs) in
            [(&mut c.full_name, &o.full_name), (&mut c.organization, &o.organization)]
        {
            let theirs = theirs.trim();
            if mine.trim().is_empty() {
                *mine = theirs.to_string();
            } else if !theirs.is_empty() && theirs != mine.trim() {
                discarded.push(theirs.to_string());
            }
        }
        add_new(&mut c.emails, &o.emails, |e| e.trim().to_lowercase());
        add_new(&mut c.phones, &o.phones, |p| {
            phone_key(p).unwrap_or_else(|| p.chars().filter(|c| !c.is_whitespace()).collect())
        });
        add_new(&mut c.categories, &o.categories, |k| k.trim().to_lowercase());
        add_new(&mut c.custom, &o.custom, CustomField::clone);
        let notes = o.notes.trim();
        if !notes.is_empty() && !c.notes.contains(notes) {
            c.notes = if c.notes.trim().is_empty() {
                notes.to_string()
            } else {
                format!("{}\n\n{notes}", c.notes.trim_end())
            };
        }
    }
    let mut seen = HashSet::new();
    discarded.retain(|d| seen.insert(d.clone()));
    Merged { contact: c, discarded }
}

fn add_new<T: Clone, K: Eq + std::hash::Hash>(to: &mut Vec<T>, from: &[T], key: impl Fn(&T) -> K) {
    let mut seen: HashSet<K> = to.iter().map(&key).collect();
    to.extend(from.iter().filter(|x| seen.insert(key(x))).cloned());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(id: i64, name: &str, emails: &[&str], phones: &[&str]) -> Contact {
        let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
        let contact = NewContact {
            full_name: name.into(),
            emails: list(emails),
            phones: list(phones),
            ..Default::default()
        };
        Contact { id, contact }
    }

    fn found(c: &[Contact], different: &[(i64, i64)]) -> Vec<(Vec<i64>, Vec<DuplicateReason>)> {
        find_duplicates(c, &different.iter().copied().collect())
            .into_iter()
            .map(|s| (s.contact_ids, s.reasons))
            .collect()
    }

    #[test]
    fn finds_the_same_person() {
        use DuplicateReason::*;
        let c = [
            contact(1, "Ana Pérez", &["ana@x.es"], &[]),
            contact(2, "Luis", &["luis@x.es"], &["+34 600 111 222"]),
            contact(3, "PEREZ, Ana", &[], &[]),
            contact(4, "A. P.", &["ANA@x.es"], &[]),
            contact(5, "Luis Gómez", &[], &["600111222"]),
            contact(6, "Luis", &[], &[]),
        ];
        assert_eq!(found(&c, &[]), [(vec![1, 3, 4], vec![Email, Name]), (vec![2, 5], vec![Phone])]);
        // What the user said is not the same person stays apart.
        assert_eq!(found(&c, &[(1, 3), (2, 5)]), [(vec![1, 4], vec![Email])]);
    }

    #[test]
    fn a_shared_phone_is_not_enough() {
        let c = [
            contact(1, "Ana Pérez", &[], &["911 000 000", "112"]),
            contact(2, "Luis Gómez", &[], &["911000000", "112"]),
        ];
        assert!(found(&c, &[]).is_empty());
    }

    #[test]
    fn merging_loses_nothing_silently() {
        let mut a = contact(1, "Ana Pérez", &["ana@x.es"], &["600 111 222"]).contact;
        a.notes = "Del máster".into();
        a.categories = vec!["Amigos".into()];
        let field = |v: &str| CustomField { label: "Cumpleaños".into(), value: v.into() };
        a.custom = vec![field("3 de mayo")];
        let mut b = contact(2, "Ana P.", &["ANA@x.es", "ana@work.es"], &["+34600111222"]).contact;
        b.organization = "ACME".into();
        b.notes = "Vive en León".into();
        b.categories = vec!["amigos".into(), "Trabajo".into()];
        b.custom = vec![field("3 de mayo"), field("4 de mayo")];
        let m = merge_contacts(&a, &[b.clone(), b]);
        assert_eq!(m.discarded, ["Ana P."]);
        let c = m.contact;
        assert_eq!((c.full_name.as_str(), c.organization.as_str()), ("Ana Pérez", "ACME"));
        assert_eq!(c.emails, ["ana@x.es", "ana@work.es"]);
        assert_eq!(c.phones, ["600 111 222"]);
        assert_eq!(c.notes, "Del máster\n\nVive en León");
        assert_eq!(c.categories, ["Amigos", "Trabajo"]);
        assert_eq!(c.custom, [field("3 de mayo"), field("4 de mayo")]);
    }
}
