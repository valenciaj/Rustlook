// SPDX-License-Identifier: GPL-3.0-or-later
//! Tareas: orden de la lista, avisos de vencimiento y limpieza de las hechas.

use crate::{Result, Service};
use chrono::{DateTime, Local, NaiveTime, TimeZone, Utc};
use rustlook_core::config::TaskSort;
use rustlook_core::{NewTask, Task};
use rustlook_store::TaskFilter;
use std::cmp::Ordering;

/// Cuándo vence: la hora límite, o el comienzo de su día (hora local) si es de día
/// completo.
pub fn due_instant(t: &NewTask) -> Option<DateTime<Utc>> {
    let due = t.due?;
    if !t.all_day {
        return Some(due);
    }
    let start = due.date_naive().and_time(NaiveTime::MIN);
    Some(Local.from_local_datetime(&start).earliest().map(|d| d.to_utc()).unwrap_or(due))
}

/// Ordena como pide la configuración. Las abiertas siempre antes que las cerradas.
pub fn sort_tasks(tasks: &mut [Task], sort: TaskSort) {
    // Sin prioridad (0) va después de la más baja (9).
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

impl Service {
    /// Tareas de la lista, con el orden de la configuración. `include_closed`:
    /// `None` usa el ajuste «mostrar las hechas».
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

    /// Tareas abiertas que vencen en `(after, until]`: las que hay que avisar.
    pub fn tasks_coming_due(
        &self,
        after: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<Task>> {
        // Las de día completo pueden vencer hasta un día antes en hora local.
        let wide = self.store().tasks_due_between(
            after - chrono::Duration::days(1),
            until + chrono::Duration::days(1),
        )?;
        Ok(wide
            .into_iter()
            .filter(|t| due_instant(&t.task).is_some_and(|d| d > after && d <= until))
            .collect())
    }

    /// Borra las tareas hechas hace más de `tasks.purge_completed_days` días.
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
        }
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

        // Sin días configurados no se borra nada; con días, solo las viejas.
        assert_eq!(svc.purge_completed_tasks().unwrap(), 0);
        let mut c = svc.settings();
        c.tasks.purge_completed_days = 1;
        svc.set_settings(&c);
        assert_eq!(svc.purge_completed_tasks().unwrap(), 0);
    }
}
