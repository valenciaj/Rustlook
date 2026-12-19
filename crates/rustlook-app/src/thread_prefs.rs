// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferencias > General > Conversaciones.

use adw::prelude::*;
use rustlook_core::config::Config;

pub struct ThreadPrefs {
    pub group: adw::PreferencesGroup,
    enabled: adw::SwitchRow,
    by_subject: adw::SwitchRow,
    other_folders: adw::SwitchRow,
    newest_first: adw::SwitchRow,
    nested: adw::SwitchRow,
    expanded: adw::SwitchRow,
}

fn switch(title: &str, subtitle: &str, active: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build()
}

impl ThreadPrefs {
    pub fn new(c: &Config) -> Self {
        let t = &c.threads;
        let p = Self {
            group: adw::PreferencesGroup::builder().title("Conversaciones").build(),
            enabled: switch(
                "Agrupar en conversaciones",
                "Una fila por hilo, con el mensaje más reciente",
                t.enabled,
            ),
            by_subject: switch(
                "Agrupar también por asunto",
                "Une «Re: Informe» con «Informe» aunque falten las cabeceras de respuesta",
                t.by_subject,
            ),
            other_folders: switch(
                "Incluir otras carpetas",
                "La conversación muestra también tus respuestas de Enviados",
                t.other_folders,
            ),
            newest_first: switch(
                "El más reciente arriba",
                "Orden de la conversación en el lector",
                t.newest_first,
            ),
            nested: switch(
                "Vista anidada",
                "Despliega cada hilo en la lista como árbol de respuestas",
                t.nested,
            ),
            expanded: switch("Hilos desplegados", "Al abrir una carpeta", t.expanded),
        };
        let rows = [
            &p.enabled,
            &p.nested,
            &p.expanded,
            &p.by_subject,
            &p.other_folders,
            &p.newest_first,
        ];
        for r in rows {
            p.group.add(r);
        }
        let update = {
            let (enabled, nested, expanded) = (p.enabled.clone(), p.nested.clone(), p.expanded.clone());
            let deps = [p.by_subject.clone(), p.other_folders.clone(), p.newest_first.clone()];
            move || {
                let on = enabled.is_active();
                deps.iter().for_each(|d| d.set_sensitive(on));
                nested.set_sensitive(on);
                expanded.set_sensitive(on && nested.is_active());
            }
        };
        update();
        let u = update.clone();
        p.enabled.connect_active_notify(move |_| u());
        p.nested.connect_active_notify(move |_| update());
        p
    }

    pub fn apply(&self, c: &mut Config) {
        c.threads.enabled = self.enabled.is_active();
        c.threads.by_subject = self.by_subject.is_active();
        c.threads.other_folders = self.other_folders.is_active();
        c.threads.newest_first = self.newest_first.is_active();
        c.threads.nested = self.nested.is_active();
        c.threads.expanded = self.expanded.is_active();
    }
}
