// SPDX-License-Identifier: GPL-3.0-or-later
//! Tasks (VTODO).

use crate::pim::{UID_SQL, conflict, invalid, parse_ts, ts};
use crate::{DavCollection, Error, Result, Store};
use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Row, params};
use rustlook_core::{NewTask, Task, TaskStatus};
use rustlook_i18n::{tr, trf};

const TASK_SELECT: &str = "SELECT id, calendar_id, uid, summary, description, due_at, all_day,
    priority, status, percent, completed_at FROM tasks";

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
        },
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
    pub fn task(&self, id: i64) -> Result<Task> {
        self.conn
            .query_row(&format!("{TASK_SELECT} WHERE id = ?1"), [id], row_to_task)
            .optional()?
            .ok_or(Error::NotFound)?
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
        rows.map(|r| r.map_err(Error::from).and_then(|x| x)).collect()
    }

    /// Open tasks with a due date in `[from, to)` (for the agenda).
    pub fn tasks_due_between(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<Task>> {
        let mut st = self.conn.prepare(&format!(
            "{TASK_SELECT} WHERE status IN ('needs_action', 'in_process')
               AND due_at >= ?1 AND due_at < ?2 ORDER BY due_at, id"
        ))?;
        let rows = st.query_map(params![ts(from), ts(to)], row_to_task)?;
        rows.map(|r| r.map_err(Error::from).and_then(|x| x)).collect()
    }

    fn check_task_calendar(&self, calendar_id: i64) -> Result<()> {
        if !self.calendar(calendar_id)?.tasks {
            return Err(Error::Invalid(tr("that calendar does not accept tasks").into()));
        }
        Ok(())
    }

    pub fn add_task(&self, t: &NewTask) -> Result<Task> {
        t.validate().map_err(invalid)?;
        self.check_task_calendar(t.calendar_id)?;
        let id = self.save_task(None, &t.clone().normalized(Utc::now()), None)?;
        self.task(id)
    }

    pub fn update_task(&self, id: i64, t: &NewTask) -> Result<Task> {
        t.validate().map_err(invalid)?;
        let old = self.task(id)?;
        if old.task.calendar_id != t.calendar_id {
            self.check_task_calendar(t.calendar_id)?;
            self.tombstone(DavCollection::Tasks, id)?;
            self.conn.execute("UPDATE tasks SET href = NULL, etag = NULL WHERE id = ?1", [id])?;
        }
        self.note_change(DavCollection::Tasks, id)?;
        let mut t = t.clone();
        if t.uid.trim().is_empty() {
            t.uid = old.task.uid;
        }
        // Marking it as completed again keeps the date it was finished.
        if t.completed.is_none() && old.task.status == TaskStatus::Completed {
            t.completed = old.task.completed;
        }
        self.save_task(Some(id), &t.normalized(Utc::now()), None)?;
        self.task(id)
    }

    /// Changes only the status (the "done" checkbox).
    pub fn set_task_status(&self, id: i64, status: TaskStatus) -> Result<Task> {
        let old = self.task(id)?;
        self.update_task(id, &NewTask { status, ..old.task })
    }

    pub fn delete_task(&self, id: i64) -> Result<()> {
        self.tombstone(DavCollection::Tasks, id)?;
        match self.conn.execute("DELETE FROM tasks WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Deletes tasks completed before `before` (and records them for deletion on the server).
    /// Returns how many.
    pub fn purge_completed_tasks(&self, before: DateTime<Utc>) -> Result<usize> {
        let ids: Vec<i64> = {
            let mut st = self
                .conn
                .prepare("SELECT id FROM tasks WHERE status = 'completed' AND completed_at < ?1")?;
            st.query_map([ts(before)], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        for id in &ids {
            self.delete_task(*id)?;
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
        ];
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
                         etag = CASE WHEN ?12 IS NULL THEN etag ELSE ?13 END, dirty = ?14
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
                             all_day, priority, status, percent, completed_at, href, etag, dirty)
                             VALUES (?1, ?2, {}, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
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
