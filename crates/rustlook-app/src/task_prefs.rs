// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferencias → Tareas: ajustes de la sección `[tasks]` de config.toml.

use crate::task_dialog::{PRIORITIES, priority_index};
use adw::prelude::*;
use rustlook_core::config::{Config, TaskSort};

const SORTS: [(&str, TaskSort); 3] = [
    ("Por fecha límite", TaskSort::Due),
    ("Por prioridad", TaskSort::Priority),
    ("Por título", TaskSort::Title),
];

pub struct TaskPrefs {
    show_completed: adw::SwitchRow,
    show_in_calendar: adw::SwitchRow,
    sort: adw::ComboRow,
    default_priority: adw::ComboRow,
    notify_due: adw::SwitchRow,
    purge_days: adw::SpinRow,
}

impl TaskPrefs {
    pub fn build(dialog: &adw::PreferencesDialog, c: &Config) -> Self {
        let t = &c.tasks;
        let page = adw::PreferencesPage::builder()
            .title("Tareas")
            .icon_name("object-select-symbolic")
            .build();
        dialog.add(&page);
        let switch = |title: &str, subtitle: &str, active: bool| {
            adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build()
        };
        let combo = |title: &str, items: &[&str], selected: usize| {
            adw::ComboRow::builder()
                .title(title)
                .model(&gtk::StringList::new(items))
                .selected(selected as u32)
                .build()
        };
        let purge_days = adw::SpinRow::with_range(0.0, 3650.0, 1.0);
        purge_days.set_title("Borrar las hechas tras (días)");
        purge_days.set_subtitle("0: no borrarlas nunca. También se borran del servidor CalDAV.");
        purge_days.set_value(t.purge_completed_days.into());
        let p = Self {
            show_completed: switch(
                "Mostrar las hechas",
                "En la lista de tareas, también las hechas y canceladas",
                t.show_completed,
            ),
            show_in_calendar: switch(
                "Mostrar en el calendario",
                "Las tareas con fecha límite salen en la agenda y marcan su día",
                t.show_in_calendar,
            ),
            sort: combo(
                "Ordenar",
                &SORTS.map(|s| s.0),
                SORTS.iter().position(|s| s.1 == t.sort).unwrap_or(0),
            ),
            default_priority: combo(
                "Prioridad de las nuevas",
                &PRIORITIES.map(|p| p.0),
                priority_index(t.default_priority),
            ),
            notify_due: switch("Avisar cuando vence una tarea", "", t.notify_due),
            purge_days,
        };
        let list = adw::PreferencesGroup::builder().title("Lista").build();
        list.add(&p.show_completed);
        list.add(&p.sort);
        list.add(&p.default_priority);
        page.add(&list);
        let more = adw::PreferencesGroup::builder()
            .title("Calendario, avisos y limpieza")
            .description(
                "Las tareas se guardan en calendarios y se sincronizan por CalDAV. \
                 Google y Microsoft no admiten tareas en el calendario: esas quedan en \
                 este equipo.",
            )
            .build();
        more.add(&p.show_in_calendar);
        more.add(&p.notify_due);
        more.add(&p.purge_days);
        page.add(&more);
        p
    }

    pub fn apply(&self, c: &mut Config) {
        let t = &mut c.tasks;
        t.show_completed = self.show_completed.is_active();
        t.show_in_calendar = self.show_in_calendar.is_active();
        t.sort = SORTS[self.sort.selected() as usize].1;
        // Si no se toca, se conserva el valor (p. ej. un 3 escrito a mano).
        let i = self.default_priority.selected() as usize;
        if i != priority_index(t.default_priority) {
            t.default_priority = PRIORITIES[i].1;
        }
        t.notify_due = self.notify_due.is_active();
        t.purge_completed_days = self.purge_days.value() as u32;
    }
}
