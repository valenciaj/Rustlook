// SPDX-License-Identifier: GPL-3.0-or-later
//! Relations between the tasks of a list: subtasks, dependencies and progress.
//!
//! Tasks may come from other programs, so nothing is taken for granted: a parent or a dependency
//! that does not exist is ignored, and loops do not hang.

use crate::TaskStatus;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// What is worked out from the other tasks of the list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskState {
    /// Percentage done: that of its subtasks if it has any, otherwise its own.
    #[serde(default)]
    pub progress: u8,
    /// Direct subtasks, without the cancelled ones.
    #[serde(default)]
    pub subtasks: u32,
    #[serde(default)]
    pub subtasks_done: u32,
    /// UIDs of the open tasks it depends on: until they are finished, it cannot be completed.
    #[serde(default)]
    pub waiting_for: Vec<String>,
}

/// What the graph needs to know of a task.
#[derive(Debug, Clone, Default)]
pub struct TaskNode {
    pub id: i64,
    pub calendar_id: i64,
    pub uid: String,
    pub parent_uid: Option<String>,
    pub depends_on: Vec<String>,
    pub status: TaskStatus,
    pub percent: u8,
}

pub struct TaskGraph {
    nodes: Vec<TaskNode>,
    by_id: HashMap<i64, usize>,
    by_uid: HashMap<(i64, String), usize>,
    children: Vec<Vec<usize>>,
}

/// Average rounded down, so that 100 % means that nothing is left.
fn average(values: &[u8]) -> u8 {
    if values.is_empty() {
        return 0;
    }
    (values.iter().map(|v| u32::from(*v)).sum::<u32>() / values.len() as u32) as u8
}

impl TaskGraph {
    pub fn new(nodes: Vec<TaskNode>) -> Self {
        let by_id = nodes.iter().enumerate().map(|(i, n)| (n.id, i)).collect();
        let by_uid: HashMap<_, _> =
            nodes.iter().enumerate().map(|(i, n)| ((n.calendar_id, n.uid.clone()), i)).collect();
        let mut g = Self { children: vec![Vec::new(); nodes.len()], nodes, by_id, by_uid };
        for i in 0..g.nodes.len() {
            if let Some(p) = g.parent(i) {
                g.children[p].push(i);
            }
        }
        g
    }

    fn find(&self, calendar_id: i64, uid: &str) -> Option<usize> {
        self.by_uid.get(&(calendar_id, uid.to_string())).copied()
    }

    pub fn by_uid(&self, calendar_id: i64, uid: &str) -> Option<&TaskNode> {
        self.find(calendar_id, uid).map(|i| &self.nodes[i])
    }

    fn parent(&self, i: usize) -> Option<usize> {
        let n = &self.nodes[i];
        self.find(n.calendar_id, n.parent_uid.as_deref()?).filter(|p| *p != i)
    }

    /// Ids of the task it is inside of, the one that is inside of...
    pub fn ancestors(&self, id: i64) -> Vec<i64> {
        let mut out = Vec::new();
        let mut next = self.by_id.get(&id).and_then(|i| self.parent(*i));
        while let Some(p) = next {
            let pid = self.nodes[p].id;
            if pid == id || out.contains(&pid) {
                break;
            }
            out.push(pid);
            next = self.parent(p);
        }
        out
    }

    /// Ids of its subtasks, theirs...
    pub fn descendants(&self, id: i64) -> Vec<i64> {
        let Some(&start) = self.by_id.get(&id) else { return Vec::new() };
        let mut seen = HashSet::from([start]);
        let (mut out, mut pending) = (Vec::new(), vec![start]);
        while let Some(i) = pending.pop() {
            for &c in &self.children[i] {
                if seen.insert(c) {
                    out.push(self.nodes[c].id);
                    pending.push(c);
                }
            }
        }
        out
    }

    /// Does `id` depend on `on`, directly or through others?
    pub fn depends(&self, id: i64, on: i64) -> bool {
        let mut seen = HashSet::new();
        let mut pending: Vec<usize> = self.by_id.get(&id).copied().into_iter().collect();
        while let Some(i) = pending.pop() {
            let n = &self.nodes[i];
            for d in n.depends_on.iter().filter_map(|d| self.find(n.calendar_id, d)) {
                if self.nodes[d].id == on {
                    return true;
                }
                if seen.insert(d) {
                    pending.push(d);
                }
            }
        }
        false
    }

    /// UIDs, among `depends_on`, of the tasks that are still open.
    pub fn waiting_for(&self, calendar_id: i64, depends_on: &[String]) -> Vec<String> {
        let open = |uid: &String| self.by_uid(calendar_id, uid).is_some_and(|n| n.status.is_open());
        depends_on.iter().filter(|d| open(d)).cloned().collect()
    }

    fn progress(&self, i: usize, seen: &mut HashSet<usize>) -> u8 {
        let n = &self.nodes[i];
        if n.status == TaskStatus::Completed {
            return 100;
        }
        if !seen.insert(i) {
            return n.percent.min(100);
        }
        let values: Vec<u8> = self.children[i]
            .iter()
            .filter(|c| self.nodes[**c].status != TaskStatus::Cancelled)
            .map(|c| self.progress(*c, seen))
            .collect();
        if values.is_empty() { n.percent.min(100) } else { average(&values) }
    }

    pub fn state(&self, id: i64) -> TaskState {
        let Some(&i) = self.by_id.get(&id) else { return TaskState::default() };
        let n = &self.nodes[i];
        let status = |c: &&usize| self.nodes[**c].status;
        let live = self.children[i].iter().filter(|c| status(c) != TaskStatus::Cancelled);
        TaskState {
            progress: self.progress(i, &mut HashSet::new()),
            subtasks: live.clone().count() as u32,
            subtasks_done: live.filter(|c| status(c) == TaskStatus::Completed).count() as u32,
            waiting_for: if n.status.is_open() {
                self.waiting_for(n.calendar_id, &n.depends_on)
            } else {
                Vec::new()
            },
        }
    }

    /// Progress of a list: the average of the tasks that are not inside another.
    pub fn list_progress(&self, calendar_id: i64) -> u8 {
        let values: Vec<u8> = (0..self.nodes.len())
            .filter(|i| {
                let n = &self.nodes[*i];
                n.calendar_id == calendar_id
                    && n.status != TaskStatus::Cancelled
                    && self.parent(*i).is_none()
            })
            .map(|i| self.progress(i, &mut HashSet::new()))
            .collect();
        average(&values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: i64, parent: Option<i64>, deps: &[i64], status: TaskStatus, p: u8) -> TaskNode {
        TaskNode {
            id,
            calendar_id: 1,
            uid: format!("u{id}"),
            parent_uid: parent.map(|p| format!("u{p}")),
            depends_on: deps.iter().map(|d| format!("u{d}")).collect(),
            status,
            percent: p,
        }
    }

    #[test]
    fn progress_and_waiting() {
        use TaskStatus::*;
        let g = TaskGraph::new(vec![
            node(1, None, &[], NeedsAction, 10),
            node(2, Some(1), &[], Completed, 100),
            node(3, Some(1), &[2, 4, 99], InProcess, 40),
            node(4, Some(1), &[], NeedsAction, 0),
            node(5, Some(1), &[], Cancelled, 0),
            node(6, Some(4), &[], Completed, 100),
            node(7, Some(4), &[], NeedsAction, 0),
            node(8, Some(77), &[], NeedsAction, 0),
        ]);
        let s = g.state(1);
        // (100 + 40 + 50) / 3; its own 10 % does not count.
        assert_eq!((s.progress, s.subtasks, s.subtasks_done), (63, 3, 1));
        assert_eq!(g.state(3).waiting_for, ["u4"]);
        assert_eq!(g.state(3).progress, 40);
        // The missing parent of 8 makes it a main task.
        assert_eq!(g.list_progress(1), 31);
        assert_eq!(g.list_progress(2), 0);
        assert_eq!(g.ancestors(6), [4, 1]);
        let mut d = g.descendants(1);
        d.sort();
        assert_eq!(d, [2, 3, 4, 5, 6, 7]);
        assert!(g.depends(3, 4) && !g.depends(4, 3));
    }

    #[test]
    fn loops_do_not_hang() {
        let open = TaskStatus::NeedsAction;
        let g = TaskGraph::new(vec![
            node(1, Some(2), &[2], open, 0),
            node(2, Some(1), &[1], open, 50),
            node(3, Some(3), &[3], open, 0),
        ]);
        assert!(g.state(1).progress <= 50);
        assert_eq!((g.ancestors(1), g.descendants(1)), (vec![2], vec![2]));
        assert!(g.depends(1, 1));
        assert!(g.descendants(3).is_empty());
        g.list_progress(1);
    }
}
