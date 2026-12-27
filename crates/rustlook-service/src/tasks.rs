// SPDX-License-Identifier: GPL-3.0-or-later
//! Tasks: list order, due notifications and clean-up of completed ones.

use crate::{Result, Service};
use chrono::{DateTime, Local, NaiveTime, TimeZone, Utc};
use rustlook_core::config::TaskSort;
use rustlook_core::{NewTask, Task};
use rustlook_store::TaskFilter;
use std::cmp::Ordering;
use std::collections::HashMap;

/// When it is due: the due time, or the start of its day (local time) if it is all-day.
pub fn due_instant(t: &NewTask) -> Option<DateTime<Utc>> {
    let due = t.due?;
    if !t.all_day {
        return Some(due);
    }
    let start = due.date_naive().and_time(NaiveTime::MIN);
    Some(Local.from_local_datetime(&start).earliest().map(|d| d.to_utc()).unwrap_or(due))
}

/// Sorts as configured. Open ones always before closed ones.
pub fn sort_tasks(tasks: &mut [Task], sort: TaskSort) {
    // No priority (0) goes after the lowest (9).
    let prio = |t: &Task| if t.task.priority == 0 { 10 } else { t.task.priority };
    let due = |a: &Task, b: &Task| match (a.task.due, b.task.due) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    let title =
        |a: &Task, b: &Task| a.task.summary.to_lowercase().cmp(&b.task.summary.to_lowercase());
    tasks.sort_by(|a, b| {
        let open = b.task.status.is_open().cmp(&a.task.status.is_open());
        let rest = match sort {
            TaskSort::Due => due(a, b).then(prio(a).cmp(&prio(b))).then(title(a, b)),
            TaskSort::Priority => prio(a).cmp(&prio(b)).then(due(a, b)).then(title(a, b)),
            TaskSort::Title => title(a, b).then(due(a, b)),
        };
        open.then(rest).then(a.id.cmp(&b.id))
    });
}

/// Puts each task after the one it is part of, with its depth. Those whose main task is not among
/// `tasks` go at the first level. The order is kept otherwise.
pub fn task_tree(tasks: Vec<Task>) -> Vec<(usize, Task)> {
    let position: HashMap<(i64, &str), usize> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| ((t.task.calendar_id, t.task.uid.as_str()), i))
        .collect();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); tasks.len()];
    let mut order = Vec::new();
    for (i, t) in tasks.iter().enumerate() {
        let parent = t.task.parent_uid.as_deref();
        match parent.and_then(|p| position.get(&(t.task.calendar_id, p))) {
            Some(p) if *p != i => children[*p].push(i),
            _ => order.push(i),
        }
    }
    let mut seen = vec![false; tasks.len()];
    let mut depths = Vec::new();
    // The rest is only not empty if other programs left tasks in a loop.
    for root in order.into_iter().chain(0..tasks.len()) {
        let mut pending = vec![(0, root)];
        while let Some((depth, i)) = pending.pop() {
            if !std::mem::replace(&mut seen[i], true) {
                depths.push((depth, i));
                pending.extend(children[i].iter().rev().map(|c| (depth + 1, *c)));
            }
        }
    }
    let mut tasks: Vec<Option<Task>> = tasks.into_iter().map(Some).collect();
    depths.into_iter().filter_map(|(d, i)| Some((d, tasks[i].take()?))).collect()
}

impl Service {
    /// Tasks for the list, in the configured order. `include_closed`: `None` uses the "show
    /// completed" setting.
    pub fn tasks(
        &self,
        calendar_id: Option<i64>,
        include_closed: Option<bool>,
    ) -> Result<Vec<Task>> {
        let conf = self.settings().tasks;
        let filter = TaskFilter {
            calendar_id,
            include_closed: include_closed.unwrap_or(conf.show_completed),
        };
        let mut v = self.store().tasks(filter)?;
        sort_tasks(&mut v, conf.sort);
        Ok(v)
    }

    /// Open tasks due in `(after, until]`: the ones to notify about.
    pub fn tasks_coming_due(
        &self,
        after: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<Task>> {
        // All-day ones can be due up to a day earlier in local time.
        let wide = self.store().tasks_due_between(
            after - chrono::Duration::days(1),
            until + chrono::Duration::days(1),
        )?;
        Ok(wide
            .into_iter()
            .filter(|t| due_instant(&t.task).is_some_and(|d| d > after && d <= until))
            .collect())
    }

    /// Deletes tasks completed more than `tasks.purge_completed_days` days ago.
    pub fn purge_completed_tasks(&self) -> Result<usize> {
        let days = self.settings().tasks.purge_completed_days;
        if days == 0 {
            return Ok(0);
        }
        let before = Utc::now() - chrono::Duration::days(days.into());
        Ok(self.store().purge_completed_tasks(before)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use rustlook_core::TaskStatus;

    fn task(id: i64, summary: &str, due: Option<u32>, priority: u8, status: TaskStatus) -> Task {
        Task {
            id,
            task: NewTask {
                calendar_id: 1,
                summary: summary.into(),
                due: due.map(|d| Utc.with_ymd_and_hms(2026, 12, d, 9, 0, 0).unwrap()),
                priority,
                status,
                ..Default::default()
            },
            state: Default::default(),
        }
    }

    #[test]
    fn tree() {
        let t = |id: i64, parent: Option<i64>| {
            let mut t = task(id, "x", None, 0, TaskStatus::NeedsAction);
            t.task.uid = id.to_string();
            t.task.parent_uid = parent.map(|p| p.to_string());
            t
        };
        let tasks = vec![
            t(1, Some(2)),
            t(2, None),
            t(3, Some(1)),
            t(4, Some(99)),
            t(5, Some(2)),
            t(6, Some(7)),
            t(7, Some(6)),
        ];
        let tree: Vec<_> = task_tree(tasks).into_iter().map(|(d, t)| (d, t.id)).collect();
        assert_eq!(tree, [(0, 2), (1, 1), (2, 3), (1, 5), (0, 4), (0, 6), (1, 7)]);
    }

    #[test]
    fn sorting() {
        use TaskStatus::*;
        let mut v = vec![
            task(1, "zeta", None, 1, NeedsAction),
            task(2, "beta", Some(25), 0, NeedsAction),
            task(3, "Alfa", Some(20), 9, NeedsAction),
            task(4, "hecha", Some(1), 1, Completed),
            task(5, "gamma", Some(25), 5, InProcess),
        ];
        let ids = |v: &[Task]| v.iter().map(|t| t.id).collect::<Vec<_>>();
        sort_tasks(&mut v, TaskSort::Due);
        assert_eq!(ids(&v), [3, 5, 2, 1, 4]);
        sort_tasks(&mut v, TaskSort::Priority);
        assert_eq!(ids(&v), [1, 5, 3, 2, 4]);
        sort_tasks(&mut v, TaskSort::Title);
        assert_eq!(ids(&v), [3, 2, 5, 1, 4]);
    }

    #[test]
    fn due_moments() {
        let t = task(1, "x", Some(20), 0, TaskStatus::NeedsAction);
        assert_eq!(due_instant(&t.task), t.task.due);
        let day = NewTask {
            due: Some(Utc.with_ymd_and_hms(2026, 12, 20, 0, 0, 0).unwrap()),
            all_day: true,
            ..t.task.clone()
        };
        let local_midnight = Local.with_ymd_and_hms(2026, 12, 20, 0, 0, 0).unwrap().to_utc();
        assert_eq!(due_instant(&day), Some(local_midnight));
        assert_eq!(due_instant(&NewTask { due: None, ..t.task }), None);
    }

    #[test]
    fn coming_due_and_purge() {
        let svc =
            Service::in_memory(std::sync::Arc::new(rustlook_secrets::MemorySecrets::default()))
                .unwrap();
        let cal = svc.store().calendars().unwrap()[0].id;
        let now = Utc::now();
        let new = |summary: &str, due: Option<DateTime<Utc>>| NewTask {
            calendar_id: cal,
            summary: summary.into(),
            due,
            ..Default::default()
        };
        let s = svc.store();
        s.add_task(&new("ya", Some(now - chrono::Duration::minutes(1)))).unwrap();
        s.add_task(&new("antes", Some(now - chrono::Duration::hours(2)))).unwrap();
        s.add_task(&new("luego", Some(now + chrono::Duration::hours(2)))).unwrap();
        let done = s.add_task(&new("hecha", None)).unwrap();
        s.set_task_status(done.id, TaskStatus::Completed).unwrap();
        drop(s);
        let due = svc.tasks_coming_due(now - chrono::Duration::minutes(5), now).unwrap();
        assert_eq!(due.iter().map(|t| t.task.summary.as_str()).collect::<Vec<_>>(), ["ya"]);
        assert_eq!(svc.tasks(None, None).unwrap().len(), 3);
        assert_eq!(svc.tasks(None, Some(true)).unwrap().len(), 4);

        // Without days configured nothing is deleted; with days, only the old ones.
        assert_eq!(svc.purge_completed_tasks().unwrap(), 0);
        let mut c = svc.settings();
        c.tasks.purge_completed_days = 1;
        svc.set_settings(&c);
        assert_eq!(svc.purge_completed_tasks().unwrap(), 0);
    }
}
