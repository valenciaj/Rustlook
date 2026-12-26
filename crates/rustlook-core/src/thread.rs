// SPDX-License-Identifier: GPL-3.0-or-later
//! Conversation threads: groups messages by Message-ID, In-Reply-To and References (like JWZ,
//! without a tree) and, on request, by subject.

use crate::MessageSummary;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Conversation: messages from oldest to newest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    /// Subject of the first message, without "Re:" or "Fwd:".
    pub subject: String,
    pub unread: usize,
    pub messages: Vec<MessageSummary>,
}

impl Thread {
    /// Most recent message: the one that represents the thread in the list.
    pub fn latest(&self) -> &MessageSummary {
        self.messages.last().expect("a thread is never empty")
    }

    /// Date that gives its place in the list.
    pub fn listed_at(&self) -> chrono::DateTime<chrono::Utc> {
        self.messages.iter().map(MessageSummary::listed_at).max().unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.messages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Reply tree in reading order (each reply under the message it answers): (depth, message)
    /// pairs. If the parent is missing, the message hangs from the closest ancestor present, or
    /// from the top level.
    pub fn tree(&self) -> Vec<(usize, MessageSummary)> {
        let msgs = &self.messages;
        let pos: HashMap<&str, usize> = msgs
            .iter()
            .enumerate()
            .filter_map(|(i, m)| Some((m.message_id.as_deref()?, i)))
            .collect();
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); msgs.len()];
        let mut roots = Vec::new();
        for (i, m) in msgs.iter().enumerate() {
            // Parent: In-Reply-To or, if it is not in the thread, the last of References that is.
            // Only an earlier one in the order is valid: that way there can be no cycles.
            let parent = m
                .in_reply_to
                .iter()
                .chain(m.references.iter().rev())
                .filter_map(|r| pos.get(r.as_str()).copied())
                .find(|&p| p < i);
            match parent {
                Some(p) => children[p].push(i),
                None => roots.push(i),
            }
        }
        let mut out = Vec::with_capacity(msgs.len());
        let mut stack: Vec<(usize, usize)> = roots.into_iter().rev().map(|r| (0, r)).collect();
        while let Some((depth, i)) = stack.pop() {
            out.push((depth, msgs[i].clone()));
            stack.extend(children[i].iter().rev().map(|&c| (depth + 1, c)));
        }
        out
    }
}

/// Reply and forward prefixes in several languages ("Re:", "RV:", "Fwd:", "AW:"...).
const PREFIXES: &[&str] = &[
    "re", "fw", "fwd", "rv", "reenv", "aw", "wg", "sv", "vs", "antw", "tr", "rif", "r", "enc",
    "res", "odp", "ynt",
];

/// Subject without reply/forward prefixes or list tags ("[list]").
pub fn strip_prefixes(subject: &str) -> &str {
    let mut s = subject.trim();
    loop {
        let before = s;
        if let Some(rest) = s.strip_prefix('[')
            && let Some(end) = rest.find(']')
        {
            s = rest[end + 1..].trim_start();
        }
        if let Some(colon) = s.find([':', '：']) {
            let head = s[..colon].trim();
            // "Re[2]" or "Re(2)".
            let word = head.split(['[', '(']).next().unwrap_or(head).trim();
            if PREFIXES.iter().any(|p| word.eq_ignore_ascii_case(p)) {
                s = s[colon..].trim_start_matches([':', '：']).trim_start();
            }
        }
        if s == before {
            return s;
        }
    }
}

/// Subject for comparison: without prefixes, extra spaces or uppercase.
pub fn normalize_subject(subject: &str) -> String {
    strip_prefixes(subject).split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Groups into threads. Returns the threads from newest to oldest; within each one, the
/// messages from oldest to newest. With `by_subject`, messages with the same normalised
/// subject are also joined (for mail without threading headers).
pub fn group(messages: Vec<MessageSummary>, by_subject: bool) -> Vec<Thread> {
    let mut uf = UnionFind::default();
    let mut nodes = Vec::with_capacity(messages.len());
    for m in &messages {
        // A message without Message-ID (or repeated in another folder) is still a node.
        let own = uf.node(&format!("#{}", m.id));
        if let Some(mid) = m.message_id.as_deref().filter(|s| !s.is_empty()) {
            let k = uf.node(mid);
            uf.union(own, k);
        }
        for r in m.references.iter().chain(&m.in_reply_to).filter(|s| !s.is_empty()) {
            let k = uf.node(r);
            uf.union(own, k);
        }
        if by_subject {
            let subj = normalize_subject(&m.subject);
            if !subj.is_empty() {
                let k = uf.node(&format!("subject:{subj}"));
                uf.union(own, k);
            }
        }
        nodes.push(own);
    }

    let mut by_root: HashMap<usize, Vec<MessageSummary>> = HashMap::new();
    let mut order = Vec::new();
    for (m, n) in messages.into_iter().zip(nodes) {
        let root = uf.find(n);
        let e = by_root.entry(root).or_insert_with(|| {
            order.push(root);
            Vec::new()
        });
        e.push(m);
    }
    let mut threads: Vec<Thread> = order
        .into_iter()
        .filter_map(|r| by_root.remove(&r))
        .map(|mut msgs| {
            msgs.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
            // The same message in two folders (e.g. Sent and Archive) is shown once.
            let mut seen = std::collections::HashSet::new();
            msgs.retain(|m| m.message_id.as_ref().is_none_or(|id| seen.insert(id.clone())));
            Thread {
                subject: strip_prefixes(&msgs[0].subject).to_string(),
                unread: msgs.iter().filter(|m| !m.flags.seen).count(),
                messages: msgs,
            }
        })
        .collect();
    threads
        .sort_by(|a, b| b.listed_at().cmp(&a.listed_at()).then(b.latest().id.cmp(&a.latest().id)));
    threads
}

#[derive(Default)]
struct UnionFind {
    ids: HashMap<String, usize>,
    parent: Vec<usize>,
}

impl UnionFind {
    fn node(&mut self, key: &str) -> usize {
        if let Some(&i) = self.ids.get(key) {
            return i;
        }
        let i = self.parent.len();
        self.parent.push(i);
        self.ids.insert(key.to_string(), i);
        i
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            // The root is the oldest node: the order of the threads is stable.
            let (lo, hi) = if a < b { (a, b) } else { (b, a) };
            self.parent[hi] = lo;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Flags;
    use chrono::{TimeZone, Utc};

    fn m(id: i64, mid: &str, irt: Option<&str>, refs: &[&str], subject: &str) -> MessageSummary {
        MessageSummary {
            id,
            folder_id: 1,
            uid: id as u32,
            message_id: Some(format!("<{mid}>")),
            in_reply_to: irt.map(|s| format!("<{s}>")),
            references: refs.iter().map(|s| format!("<{s}>")).collect(),
            subject: subject.into(),
            from: None,
            to: vec![],
            cc: vec![],
            date: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap() + chrono::Duration::hours(id),
            flags: Flags { seen: id % 2 == 0, ..Default::default() },
            size: 0,
            snippet: String::new(),
            has_attachments: false,
            labels: vec![],
            snoozed_until: None,
            returned_at: None,
        }
    }

    #[test]
    fn normalizes_subjects() {
        assert_eq!(normalize_subject("Re: RE: Fwd: Hola  mundo"), "hola mundo");
        assert_eq!(normalize_subject("RV: [lista] Re[2]: Hola"), "hola");
        assert_eq!(normalize_subject("AW: Antw: Treffen"), "treffen");
        assert_eq!(normalize_subject("Recordatorio: cita"), "recordatorio: cita");
        assert_eq!(normalize_subject(""), "");
        assert_eq!(strip_prefixes("RE: Re: Cena el Viernes"), "Cena el Viernes");
    }

    #[test]
    fn groups_by_headers() {
        let list = vec![
            m(1, "a", None, &[], "Cena"),
            m(2, "b", Some("a"), &["a"], "Re: Cena"),
            m(3, "x", None, &[], "Otra cosa"),
            // Replies to "b" but only carries References.
            m(4, "c", None, &["a", "b"], "Re: Cena"),
        ];
        let t = group(list, false);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].messages.iter().map(|m| m.id).collect::<Vec<_>>(), vec![1, 2, 4]);
        assert_eq!(t[0].latest().id, 4);
        assert_eq!(t[0].subject, "Cena");
        assert_eq!(t[0].unread, 1);
        assert_eq!(t[1].messages[0].id, 3);
    }

    #[test]
    fn reply_tree() {
        let list = vec![
            m(1, "a", None, &[], "Cena"),
            m(2, "b", Some("a"), &["a"], "Re: Cena"),
            m(3, "c", Some("a"), &["a"], "Re: Cena"),
            m(4, "d", Some("b"), &["a", "b"], "Re: Cena"),
            // Its parent is missing: it hangs from the closest ancestor that is present.
            m(5, "e", Some("zz"), &["a", "zz"], "Re: Cena"),
        ];
        let t = group(list, false);
        let tree: Vec<_> = t[0].tree().into_iter().map(|(d, m)| (d, m.id)).collect();
        assert_eq!(tree, vec![(0, 1), (1, 2), (2, 4), (1, 3), (1, 5)]);
    }

    #[test]
    fn joins_by_missing_parent() {
        // The original message is not in the folder, but both replies refer to it.
        let list =
            vec![m(5, "r1", Some("orig"), &[], "Re: X"), m(6, "r2", Some("orig"), &[], "Re: X")];
        assert_eq!(group(list, false).len(), 1);
    }

    #[test]
    fn by_subject_only_on_request() {
        let list = || vec![m(1, "a", None, &[], "Informe"), m(2, "b", None, &[], "RE: informe")];
        assert_eq!(group(list(), false).len(), 2);
        assert_eq!(group(list(), true).len(), 1);
    }

    #[test]
    fn removes_duplicates_across_folders() {
        let mut copy = m(9, "a", None, &[], "Cena");
        copy.folder_id = 2;
        let t = group(vec![m(1, "a", None, &[], "Cena"), copy], false);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].len(), 1);
    }
}
