// SPDX-License-Identifier: GPL-3.0-or-later
//! Task lists: the calendars that accept tasks. Those created as lists do not accept events.

use crate::pim::row_to_calendar;
use crate::{Error, Result, Store};
use rustlook_core::{Calendar, NewCalendar, TaskList};
use rustlook_i18n::tr;

/// Name without surrounding spaces, or an error if there is nothing left.
pub fn task_list_name(name: &str) -> Result<&str> {
    match name.trim() {
        "" => Err(Error::Invalid(tr("the group needs a name").into())),
        n => Ok(n),
    }
}

impl Store {
    pub fn task_lists(&self) -> Result<Vec<TaskList>> {
        let mut st = self.conn.prepare(
            "SELECT id, name, color, account_id, remote_id, dav_account_id, has_events, has_tasks,
               (SELECT COUNT(*) FROM tasks t WHERE t.calendar_id = c.id
                  AND status IN ('needs_action', 'in_process')),
               (SELECT COUNT(*) FROM tasks t WHERE t.calendar_id = c.id)
             FROM calendars c WHERE has_tasks ORDER BY id",
        )?;
        let graph = self.task_graph()?;
        let rows = st.query_map([], |r| {
            let calendar = row_to_calendar(r)?;
            let progress = graph.list_progress(calendar.id);
            Ok(TaskList { calendar, open: r.get(8)?, total: r.get(9)?, progress })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn task_list(&self, id: i64) -> Result<TaskList> {
        self.task_lists()?.into_iter().find(|l| l.calendar.id == id).ok_or(Error::NotFound)
    }

    /// Creates a list on this computer only.
    pub fn add_task_list(&self, name: &str) -> Result<Calendar> {
        let name = task_list_name(name)?.to_string();
        let c = self.add_calendar(&NewCalendar { name, ..Default::default() })?;
        self.set_calendar_components(c.id, false, true)?;
        self.calendar(c.id)
    }

    /// Changes the name here; on the server, whoever calls this does it.
    pub fn rename_task_list(&self, id: i64, name: &str) -> Result<()> {
        let name = task_list_name(name)?;
        match self
            .conn
            .execute("UPDATE calendars SET name = ?2 WHERE id = ?1 AND has_tasks", (id, name))?
        {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlook_core::{NewTask, TaskStatus};

    #[test]
    fn create_count_rename() {
        let s = Store::open_in_memory().unwrap();
        // "Personal", for events and tasks.
        assert_eq!(s.task_lists().unwrap().len(), 1);
        assert!(matches!(s.add_task_list("  "), Err(Error::Invalid(_))));
        let c = s.add_task_list(" Compra ").unwrap();
        assert_eq!((c.calendar.name.as_str(), c.events, c.tasks), ("Compra", false, true));
        for (summary, status) in
            [("Pan", TaskStatus::NeedsAction), ("Leche", TaskStatus::Completed)]
        {
            let t = NewTask {
                calendar_id: c.id,
                summary: summary.into(),
                status,
                ..Default::default()
            };
            s.add_task(&t).unwrap();
        }
        let l = s.task_list(c.id).unwrap();
        assert_eq!((l.open, l.total), (1, 2));

        s.rename_task_list(c.id, "Súper").unwrap();
        assert_eq!(s.calendar(c.id).unwrap().calendar.name, "Súper");
        assert!(matches!(s.rename_task_list(c.id, ""), Err(Error::Invalid(_))));
        assert!(matches!(s.rename_task_list(99, "x"), Err(Error::NotFound)));

        // A calendar without tasks is not a list.
        s.set_calendar_components(c.id, true, false).unwrap();
        assert!(matches!(s.task_list(c.id), Err(Error::NotFound)));
        assert!(matches!(s.rename_task_list(c.id, "x"), Err(Error::NotFound)));
    }
}
