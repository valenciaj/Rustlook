// SPDX-License-Identifier: GPL-3.0-or-later
//! Tasks (VTODO).

use crate::pim::{UID_SQL, conflict, invalid, lines, parse_ts, split, ts};
use crate::{DavCollection, Error, Result, Store};
use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Row, params};
use rustlook_core::{NewTask, Task, TaskGraph, TaskNode, TaskStatus};
use rustlook_i18n::{tr, trf};
use std::collections::HashSet;

const TASK_SELECT: &str = "SELECT id, calendar_id, uid, summary, description, due_at, all_day,
    priority, status, percent, completed_at, parent_uid, depends_on, labels FROM tasks";

fn status_db(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::NeedsAction => "needs_action",
        TaskStatus::InProcess => "in_process",
        TaskStatus::Completed => "completed",
        TaskStatus::Cancelled => "cancelled",
    }
}

fn status_from_db(s: &str) -> TaskStatus {
    match s {
        "in_process" => TaskStatus::InProcess,
        "completed" => TaskStatus::Completed,
        "cancelled" => TaskStatus::Cancelled,
        _ => TaskStatus::NeedsAction,
    }
}

fn opt_ts(s: Option<String>) -> Result<Option<DateTime<Utc>>> {
    s.map(parse_ts).transpose()
}

fn row_to_task(r: &Row) -> rusqlite::Result<Result<Task>> {
    let (due, completed): (Option<String>, Option<String>) = (r.get(5)?, r.get(10)?);
    let (due, completed) = match (opt_ts(due), opt_ts(completed)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return Ok(Err(e)),
    };
    let status: String = r.get(8)?;
    Ok(Ok(Task {
        id: r.get(0)?,
        task: NewTask {
            calendar_id: r.get(1)?,
            uid: r.get(2)?,
            summary: r.get(3)?,
            description: r.get(4)?,
            due,
            all_day: r.get(6)?,
            priority: r.get(7)?,
            status: status_from_db(&status),
            percent: r.get(9)?,
            completed,
            parent_uid: r.get(11)?,
            depends_on: split(r.get(12)?),
            labels: split(r.get(13)?),
        },
        state: Default::default(),
    }))
}

/// Which tasks to list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaskFilter {
    pub calendar_id: Option<i64>,
    /// Include completed and cancelled ones.
    pub include_closed: bool,
}

impl Store {
    pub(crate) fn stored_task(&self, id: i64) -> Result<Task> {
        self.conn
            .query_row(&format!("{TASK_SELECT} WHERE id = ?1"), [id], row_to_task)
            .optional()?
            .ok_or(Error::NotFound)?
    }

    pub fn task(&self, id: i64) -> Result<Task> {
        let mut t = self.stored_task(id)?;
        t.state = self.task_graph()?.state(id);
        Ok(t)
    }

    /// Relations between all the tasks.
    pub fn task_graph(&self) -> Result<TaskGraph> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, calendar_id, uid, parent_uid, depends_on, status, percent FROM tasks
             ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            let status: String = r.get(5)?;
            Ok(TaskNode {
                id: r.get(0)?,
                calendar_id: r.get(1)?,
                uid: r.get(2)?,
                parent_uid: r.get(3)?,
                depends_on: split(r.get(4)?),
                status: status_from_db(&status),
                percent: r.get(6)?,
            })
        })?;
        Ok(TaskGraph::new(rows.collect::<rusqlite::Result<_>>()?))
    }

    fn with_state(&self, mut tasks: Vec<Task>) -> Result<Vec<Task>> {
        let graph = self.task_graph()?;
        for t in &mut tasks {
            t.state = graph.state(t.id);
        }
        Ok(tasks)
    }

    /// Tasks sorted by due date (undated last), priority and title.
    pub fn tasks(&self, f: TaskFilter) -> Result<Vec<Task>> {
        let mut st = self.conn.prepare(&format!(
            "{TASK_SELECT} WHERE (?1 IS NULL OR calendar_id = ?1)
               AND (?2 OR status IN ('needs_action', 'in_process'))
             ORDER BY due_at IS NULL, due_at, priority = 0, priority,
                      summary COLLATE NOCASE, id"
        ))?;
        let rows = st.query_map(params![f.calendar_id, f.include_closed], row_to_task)?;
        let tasks = rows.map(|r| r.map_err(Error::from).and_then(|x| x)).collect::<Result<_>>()?;
        self.with_state(tasks)
    }

    /// Open tasks with a due date in `[from, to)` (for the agenda).
    pub fn tasks_due_between(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<Task>> {
        let mut st = self.conn.prepare(&format!(
            "{TASK_SELECT} WHERE status IN ('needs_action', 'in_process')
               AND due_at >= ?1 AND due_at < ?2 ORDER BY due_at, id"
        ))?;
        let rows = st.query_map(params![ts(from), ts(to)], row_to_task)?;
        let tasks = rows.map(|r| r.map_err(Error::from).and_then(|x| x)).collect::<Result<_>>()?;
        self.with_state(tasks)
    }

    fn check_task_calendar(&self, calendar_id: i64) -> Result<()> {
        if !self.calendar(calendar_id)?.tasks {
            return Err(Error::Invalid(tr("that calendar does not accept tasks").into()));
        }
        Ok(())
    }

    /// The parent and the dependencies exist in the list and do not go round in circles. `id`:
    /// the task that is being changed.
    fn check_relations(graph: &TaskGraph, id: Option<i64>, t: &NewTask) -> Result<()> {
        let invalid = |m: &str| Err(Error::Invalid(m.into()));
        if let Some(p) = &t.parent_uid {
            let Some(p) = graph.by_uid(t.calendar_id, p) else {
                return invalid(tr("the main task is not in the group"));
            };
            if id.is_some_and(|id| p.id == id || graph.ancestors(p.id).contains(&id)) {
                return invalid(tr("a task cannot be inside itself"));
            }
        }
        // It would never end: the main task is completed with everything inside.
        let mut above: Vec<i64> = Vec::new();
        if let Some(p) = t.parent_uid.as_ref().and_then(|p| graph.by_uid(t.calendar_id, p)) {
            above = graph.ancestors(p.id);
            above.push(p.id);
        }
        for d in &t.depends_on {
            let Some(d) = graph.by_uid(t.calendar_id, d) else {
                return invalid(tr("a task it depends on is not in the group"));
            };
            if id.is_some_and(|id| d.id == id || graph.depends(d.id, id)) {
                return invalid(tr("two tasks cannot wait for each other"));
            }
            if above.contains(&d.id) {
                return invalid(tr("a subtask cannot wait for the task it is part of"));
            }
        }
        Ok(())
    }

    fn check_not_waiting(&self, graph: &TaskGraph, t: &NewTask) -> Result<()> {
        let waiting = graph.waiting_for(t.calendar_id, &t.depends_on);
        let Some(first) = waiting.first().and_then(|u| graph.by_uid(t.calendar_id, u)) else {
            return Ok(());
        };
        let name = self.stored_task(first.id)?.task.summary;
        Err(Error::Invalid(trf!("first “{}” has to be finished", name)))
    }

    /// What a change of status means for the related tasks: a completed one completes its
    /// subtasks, and an open one reopens those it is inside of.
    fn spread_status(&self, id: i64, status: TaskStatus) -> Result<()> {
        let graph = self.task_graph()?;
        let (related, to) = match status {
            TaskStatus::Completed => (graph.descendants(id), TaskStatus::Completed),
            TaskStatus::Cancelled => return Ok(()),
            _ => (graph.ancestors(id), TaskStatus::InProcess),
        };
        for other in related {
            let mut t = self.stored_task(other)?.task;
            let change = match to {
                TaskStatus::Completed => t.status.is_open(),
                _ => t.status == TaskStatus::Completed,
            };
            if change {
                t.status = to;
                if to != TaskStatus::Completed {
                    t.percent = 0;
                }
                self.save_task(Some(other), &t.normalized(Utc::now()), None)?;
            }
        }
        Ok(())
    }

    pub fn add_task(&self, t: &NewTask) -> Result<Task> {
        t.validate().map_err(invalid)?;
        self.check_task_calendar(t.calendar_id)?;
        let t = t.clone().normalized(Utc::now());
        let graph = self.task_graph()?;
        Self::check_relations(&graph, None, &t)?;
        if t.status == TaskStatus::Completed {
            self.check_not_waiting(&graph, &t)?;
        }
        let tx = self.conn.unchecked_transaction()?;
        let id = self.save_task(None, &t, None)?;
        self.spread_status(id, t.status)?;
        tx.commit()?;
        self.pim_changed();
        self.task(id)
    }

    /// Adds a task of a file. Its relations are kept as they come, like those of a server: the
    /// tasks they point to may come later in the file.
    pub(crate) fn import_task(&self, t: &NewTask) -> Result<i64> {
        t.validate().map_err(invalid)?;
        self.check_task_calendar(t.calendar_id)?;
        let id = self.save_task(None, &t.clone().normalized(Utc::now()), None)?;
        self.pim_changed();
        Ok(id)
    }

    /// Changes a task. If it goes to another list, its subtasks go with it, and it leaves behind
    /// the relations with the tasks that stay.
    pub fn update_task(&self, id: i64, t: &NewTask) -> Result<Task> {
        t.validate().map_err(invalid)?;
        let old = self.stored_task(id)?.task;
        let mut t = t.clone();
        if t.uid.trim().is_empty() {
            t.uid = old.uid.clone();
        }
        // Marking it as completed again keeps the date it was finished.
        if t.completed.is_none() && old.status == TaskStatus::Completed {
            t.completed = old.completed;
        }
        let mut t = t.normalized(Utc::now());
        let graph = self.task_graph()?;
        let completes = t.status == TaskStatus::Completed && old.status != TaskStatus::Completed;
        let tx = self.conn.unchecked_transaction()?;
        if old.calendar_id != t.calendar_id {
            self.check_task_calendar(t.calendar_id)?;
            let there = |uid: &String| graph.by_uid(t.calendar_id, uid).is_some();
            t.parent_uid = t.parent_uid.filter(there);
            t.depends_on.retain(there);
            Self::check_relations(&graph, Some(id), &t)?;
            let mut moved = vec![old.uid.clone()];
            let subtasks = graph.descendants(id);
            for s in &subtasks {
                moved.push(self.stored_task(*s)?.task.uid);
            }
            self.leave_list(id)?;
            for s in subtasks {
                let mut s_task = self.stored_task(s)?.task;
                self.leave_list(s)?;
                s_task.calendar_id = t.calendar_id;
                s_task.depends_on.retain(|d| moved.contains(d));
                self.save_task(Some(s), &s_task, None)?;
            }
        } else if (&t.parent_uid, &t.depends_on) != (&old.parent_uid, &old.depends_on) {
            Self::check_relations(&graph, Some(id), &t)?;
        }
        if completes {
            self.check_not_waiting(&graph, &t)?;
        }
        self.save_task(Some(id), &t, None)?;
        // Its relations point to its UID.
        if t.uid != old.uid {
            let related: Vec<i64> = self
                .conn
                .prepare(
                    "SELECT id FROM tasks WHERE calendar_id = ?1 AND (parent_uid = ?2
                       OR instr(char(10) || depends_on || char(10), char(10) || ?2 || char(10)))",
                )?
                .query_map(params![t.calendar_id, old.uid], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for r in related {
                self.note_change(DavCollection::Tasks, r)?;
            }
            self.conn.execute(
                "UPDATE tasks SET dirty = 1, depends_on = trim(replace(char(10) || depends_on
                   || char(10), char(10) || ?2 || char(10), char(10) || ?3 || char(10)), char(10))
                 WHERE calendar_id = ?1
                   AND instr(char(10) || depends_on || char(10), char(10) || ?2 || char(10))",
                params![t.calendar_id, old.uid, t.uid],
            )?;
            self.conn.execute(
                "UPDATE tasks SET parent_uid = ?3, dirty = 1 WHERE calendar_id = ?1 AND parent_uid = ?2",
                params![t.calendar_id, old.uid, t.uid],
            )?;
        }
        if completes || t.status.is_open() {
            self.spread_status(id, t.status)?;
        }
        tx.commit()?;
        self.pim_changed();
        self.task(id)
    }

    /// On the server, changing list means deleting it from the old one.
    fn leave_list(&self, id: i64) -> Result<()> {
        self.tombstone(DavCollection::Tasks, id)?;
        self.conn.execute("UPDATE tasks SET href = NULL, etag = NULL WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Changes only the status (the "done" checkbox).
    pub fn set_task_status(&self, id: i64, status: TaskStatus) -> Result<Task> {
        let old = self.stored_task(id)?;
        self.update_task(id, &NewTask { status, ..old.task })
    }

    /// Deletes a task and its subtasks.
    pub fn delete_task(&self, id: i64) -> Result<()> {
        self.stored_task(id)?;
        let mut ids = self.task_graph()?.descendants(id);
        ids.push(id);
        let tx = self.conn.unchecked_transaction()?;
        for id in ids {
            self.tombstone(DavCollection::Tasks, id)?;
            self.conn.execute("DELETE FROM tasks WHERE id = ?1", [id])?;
        }
        Ok(tx.commit()?)
    }

    /// Deletes tasks completed before `before` (and records them for deletion on the server).
    /// Those inside a task that stays, and those with a subtask that stays, are kept: they are
    /// part of its progress. Returns how many.
    pub fn purge_completed_tasks(&self, before: DateTime<Utc>) -> Result<usize> {
        let ids: Vec<i64> = {
            let mut st = self
                .conn
                .prepare("SELECT id FROM tasks WHERE status = 'completed' AND completed_at < ?1")?;
            st.query_map([ts(before)], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let graph = self.task_graph()?;
        let old: HashSet<i64> = ids.iter().copied().collect();
        let related = |id: i64| graph.ancestors(id).into_iter().chain(graph.descendants(id));
        let ids: Vec<i64> =
            ids.into_iter().filter(|id| related(*id).all(|r| old.contains(&r))).collect();
        for id in &ids {
            // It may have gone with the one it was inside of.
            match self.delete_task(*id) {
                Ok(()) | Err(Error::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(ids.len())
    }

    /// Inserts (`id` None) or updates. With `remote` it comes from the server: stores
    /// `href`/`etag` and is left clean; otherwise it is pending upload.
    pub(crate) fn save_task(
        &self,
        id: Option<i64>,
        t: &NewTask,
        remote: Option<(&str, Option<&str>)>,
    ) -> Result<i64> {
        let (href, etag) = remote.unzip();
        let p = params![
            id,
            t.calendar_id,
            t.uid.trim(),
            t.summary.trim(),
            t.description,
            t.due.map(ts),
            t.all_day,
            t.priority.min(9),
            status_db(t.status),
            t.percent.min(100),
            t.completed.map(ts),
            href,
            etag.flatten(),
            remote.is_none(),
            t.parent_uid,
            lines(&t.depends_on),
            lines(&t.labels),
        ];
        if let (Some(id), None) = (id, remote) {
            self.note_change(DavCollection::Tasks, id)?;
        }
        let what = || trf!("task {}", t.uid);
        match id {
            Some(id) => {
                // Without `remote`, href/etag are kept (to upload over it).
                self.conn
                    .execute(
                        "UPDATE tasks SET calendar_id = ?2, uid = ?3, summary = ?4,
                         description = ?5, due_at = ?6, all_day = ?7, priority = ?8,
                         status = ?9, percent = ?10, completed_at = ?11,
                         href = COALESCE(?12, href),
                         etag = CASE WHEN ?12 IS NULL THEN etag ELSE ?13 END, dirty = ?14,
                         parent_uid = ?15, depends_on = ?16, labels = ?17
                         WHERE id = ?1",
                        p,
                    )
                    .map_err(|e| conflict(e, &what()))?;
                Ok(id)
            }
            None => {
                self.conn
                    .execute(
                        &format!(
                            "INSERT INTO tasks (id, calendar_id, uid, summary, description, due_at,
                             all_day, priority, status, percent, completed_at, href, etag, dirty,
                             parent_uid, depends_on, labels)
                             VALUES (?1, ?2, {}, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                             ?15, ?16, ?17)",
                            UID_SQL.replace("?1", "?3")
                        ),
                        p,
                    )
                    .map_err(|e| conflict(e, &what()))?;
                Ok(self.conn.last_insert_rowid())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DavCollection;

    struct Tree {
        s: Store,
        list: i64,
    }

    impl Tree {
        fn new() -> Self {
            let s = Store::open_in_memory().unwrap();
            let list = s.add_task_list("Obra").unwrap().id;
            Self { s, list }
        }
        fn new_task(&self, uid: &str, parent: Option<&str>, deps: &[&str]) -> NewTask {
            NewTask {
                calendar_id: self.list,
                uid: uid.into(),
                summary: uid.into(),
                parent_uid: parent.map(Into::into),
                depends_on: deps.iter().map(|d| d.to_string()).collect(),
                ..Default::default()
            }
        }
        fn add(&self, uid: &str, parent: Option<&str>, deps: &[&str]) -> i64 {
            self.s.add_task(&self.new_task(uid, parent, deps)).unwrap().id
        }
        fn status(&self, id: i64) -> TaskStatus {
            self.s.task(id).unwrap().task.status
        }
    }

    #[test]
    fn subtasks_follow_the_main_task() {
        use TaskStatus::*;
        let t = Tree::new();
        let (house, wall, door) = (
            t.add("casa", None, &[]),
            t.add("pared", Some("casa"), &[]),
            t.add("puerta", Some("casa"), &[]),
        );
        let brick = t.add("ladrillo", Some("pared"), &[]);
        t.s.set_task_status(door, Completed).unwrap();
        let state = t.s.task(house).unwrap().state;
        assert_eq!((state.progress, state.subtasks, state.subtasks_done), (50, 2, 1));
        assert_eq!(t.s.task_list(t.list).unwrap().progress, 50);

        // Completing it completes what is inside; reopening something reopens where it is.
        t.s.set_task_status(house, Completed).unwrap();
        assert_eq!((t.status(wall), t.status(brick)), (Completed, Completed));
        t.s.set_task_status(brick, NeedsAction).unwrap();
        assert_eq!((t.status(wall), t.status(house)), (InProcess, InProcess));
        assert_eq!(t.status(door), Completed);

        // Not inside itself, nor inside something that is not there.
        for (id, uid, parent) in
            [(house, "casa", "ladrillo"), (wall, "pared", "pared"), (wall, "pared", "nada")]
        {
            let bad = t.s.update_task(id, &t.new_task(uid, Some(parent), &[]));
            assert!(matches!(bad, Err(Error::Invalid(_))), "{uid} in {parent}");
        }

        // The clean-up leaves alone what is part of an open task.
        let later = Utc::now() + chrono::Duration::days(1);
        assert_eq!(t.s.purge_completed_tasks(later).unwrap(), 0);
        t.s.set_task_status(house, Completed).unwrap();
        assert_eq!(t.s.purge_completed_tasks(later).unwrap(), 4);
        assert!(t.s.task(brick).is_err());
    }

    #[test]
    fn dependencies() {
        let t = Tree::new();
        let (a, b) = (t.add("a", None, &[]), t.add("b", None, &["a"]));
        assert_eq!(t.s.task(b).unwrap().state.waiting_for, ["a"]);
        let e = t.s.set_task_status(b, TaskStatus::Completed).unwrap_err();
        assert!(matches!(&e, Error::Invalid(m) if m.contains("“a”")), "{e}");
        assert!(t.s.update_task(a, &t.new_task("a", None, &["b"])).is_err());
        assert!(t.s.update_task(a, &t.new_task("a", None, &["a"])).is_err());
        assert!(t.s.add_task(&t.new_task("c", None, &["nada"])).is_err());
        assert!(t.s.add_task(&t.new_task("c", Some("a"), &["a"])).is_err());
        // If its UID changes, it is still the same task.
        t.s.update_task(a, &t.new_task("a2", None, &[])).unwrap();
        assert_eq!(t.s.task(b).unwrap().task.depends_on, ["a2"]);
        t.s.set_task_status(a, TaskStatus::Completed).unwrap();
        t.s.set_task_status(b, TaskStatus::Completed).unwrap();
    }

    /// Completing the main task here changes the subtask too: that change is merged with the one of
    /// the server, and a clash can be settled.
    #[test]
    fn relations_merge_with_the_server() {
        use rustlook_core::ConflictPolicy;
        let t = Tree::new();
        let a = t.add("a", None, &[]);
        let b = t.add("b", Some("a"), &[]);
        for (id, href) in [(a, "/a.ics"), (b, "/b.ics")] {
            let sent = t.s.item_json(DavCollection::Tasks, id).unwrap();
            t.s.mark_uploaded(DavCollection::Tasks, t.list, id, href, None, &sent).unwrap();
        }
        let mut there = t.s.item_json(DavCollection::Tasks, b).unwrap();
        there["labels"] = serde_json::json!(["Casa"]);
        t.s.set_task_status(a, TaskStatus::Completed).unwrap();
        let save = |v: &serde_json::Value| {
            t.s.save_remote(DavCollection::Tasks, "/b.ics", None, v, None, ConflictPolicy::Local)
        };
        assert_eq!(save(&there).unwrap(), crate::Saved::Merged { pending: true, clash: false });
        let merged = t.s.task(b).unwrap().task;
        assert_eq!(
            (merged.status, &merged.labels[..]),
            (TaskStatus::Completed, &["Casa".into()][..])
        );
        assert_eq!(merged.parent_uid.as_deref(), Some("a"));

        there["status"] = serde_json::json!("in_process");
        there["percent"] = serde_json::json!(30);
        assert_eq!(save(&there).unwrap(), crate::Saved::Merged { pending: true, clash: true });
        let clash = t.s.sync_conflicts().unwrap()[0].id;
        t.s.resolve_conflict(clash, true).unwrap();
        assert_eq!(t.s.task(b).unwrap().task.percent, 30);
        assert!(t.s.sync_conflicts().unwrap().is_empty());
    }

    #[test]
    fn move_and_delete_with_subtasks() {
        let t = Tree::new();
        let other = t.s.add_task_list("Otra").unwrap().id;
        t.add("raiz", None, &[]);
        t.add("fuera", None, &[]);
        let a = t.add("a", Some("raiz"), &["fuera"]);
        let b = t.add("b", Some("a"), &["fuera"]);
        let c = t.add("c", Some("a"), &["b"]);
        let sent = t.s.item_json(DavCollection::Tasks, b).unwrap();
        t.s.mark_uploaded(DavCollection::Tasks, t.list, b, "/b.ics", None, &sent).unwrap();
        let task = t.s.task(a).unwrap().task;
        let moved = t.s.update_task(a, &NewTask { calendar_id: other, ..task }).unwrap().task;
        // What stays in the old list is no longer related.
        assert_eq!((moved.parent_uid, moved.depends_on.len()), (None, 0));
        let (b_task, c_task) = (t.s.task(b).unwrap().task, t.s.task(c).unwrap().task);
        assert_eq!((b_task.calendar_id, b_task.depends_on.len()), (other, 0));
        assert_eq!(
            (c_task.parent_uid.as_deref(), c_task.depends_on),
            (Some("a"), vec!["b".into()])
        );
        assert_eq!(t.s.tombstones(DavCollection::Calendar, t.list).unwrap().len(), 1);

        t.s.delete_task(a).unwrap();
        assert!(t.s.task(b).is_err() && t.s.task(c).is_err());
        assert_eq!(t.s.task_list(t.list).unwrap().total, 2);
        assert!(matches!(t.s.delete_task(a), Err(Error::NotFound)));
    }

    #[test]
    fn labels_are_cleaned_up() {
        let t = Tree::new();
        let labels = [" Casa ", "casa", "", "Fin de\nsemana"].map(String::from).to_vec();
        let saved = t.s.add_task(&NewTask { labels, ..t.new_task("a", None, &[]) }).unwrap().task;
        assert_eq!(saved.labels, ["Casa", "Fin de semana"]);
        assert!(saved.has_label("CASA") && !saved.has_label("Cas"));
    }
}
