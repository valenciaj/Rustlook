// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferencias → General → Archivo: subcarpetas por fecha y archivado automático.

use adw::prelude::*;
use rustlook_core::config::{ArchiveConfig, ArchiveGranularity, Config};
use rustlook_service::Service;
use std::sync::Arc;

const GRANULARITIES: [ArchiveGranularity; 3] =
    [ArchiveGranularity::Single, ArchiveGranularity::Yearly, ArchiveGranularity::Monthly];

pub struct ArchivePrefs {
    granularity: adw::ComboRow,
    auto: adw::SwitchRow,
    days: adw::SpinRow,
    inbox: gtk::CheckButton,
    sent: gtk::CheckButton,
    other: gtk::CheckButton,
    keep_unread: adw::SwitchRow,
    keep_flagged: adw::SwitchRow,
    folders: adw::ActionRow,
    now: adw::ActionRow,
    run: gtk::Button,
}

impl ArchivePrefs {
    /// Crea los controles; [`Self::attach`] los pone en la página.
    pub fn new(c: &ArchiveConfig, service: &Arc<Service>) -> Self {
        let granularity = adw::ComboRow::builder()
            .title("Subcarpetas")
            .subtitle("Según la fecha del mensaje")
            .model(&gtk::StringList::new(&[
                "Ninguna",
                "Una por año (Archivo/2025)",
                "Por año y mes (Archivo/2025/2025-03)",
            ]))
            .selected(GRANULARITIES.iter().position(|g| *g == c.granularity).unwrap_or(1) as u32)
            .build();
        let auto = adw::SwitchRow::builder()
            .title("Archivar automáticamente")
            .subtitle("Mueve al archivo los mensajes antiguos al sincronizar")
            .active(c.auto)
            .build();
        let days = adw::SpinRow::with_range(1.0, 3650.0, 1.0);
        days.set_title("Más antiguos de (días)");
        days.set_value(f64::from(c.older_than_days));
        let check = |label: &str, on: bool| {
            gtk::CheckButton::builder().label(label).active(on).valign(gtk::Align::Center).build()
        };
        let (inbox, sent, other) = (
            check("Entrada", c.inbox),
            check("Enviados", c.sent),
            check("Las tuyas", c.other_folders),
        );
        let folders = adw::ActionRow::builder()
            .title("Carpetas")
            .subtitle("«Las tuyas»: las que has creado tú (nunca papelera, spam ni borradores)")
            .build();
        for b in [&inbox, &sent, &other] {
            folders.add_suffix(b);
        }
        let keep_unread =
            adw::SwitchRow::builder().title("Dejar los no leídos").active(c.keep_unread).build();
        let keep_flagged =
            adw::SwitchRow::builder().title("Dejar los destacados").active(c.keep_flagged).build();
        let now = adw::ActionRow::builder().title("Archivar ya").subtitle(pending(service)).build();
        let run = gtk::Button::builder().label("Archivar ahora").valign(gtk::Align::Center).build();
        now.add_suffix(&run);

        Self {
            granularity,
            auto,
            days,
            inbox,
            sent,
            other,
            keep_unread,
            keep_flagged,
            folders,
            now,
            run,
        }
    }

    /// Añade el grupo «Archivo» a la página.
    pub fn attach(&self, page: &adw::PreferencesPage, service: &Arc<Service>) {
        let gr = adw::PreferencesGroup::builder()
            .title("Archivo")
            .description(
                "Archivar lleva el mensaje a la carpeta de archivo de su cuenta. \
                 El archivado automático lo hace solo con lo antiguo cada vez que se sincroniza.",
            )
            .build();
        for r in [
            self.granularity.upcast_ref::<gtk::Widget>(),
            self.auto.upcast_ref(),
            self.days.upcast_ref(),
            self.folders.upcast_ref(),
            self.keep_unread.upcast_ref(),
            self.keep_flagged.upcast_ref(),
            self.now.upcast_ref(),
        ] {
            gr.add(r);
        }
        page.add(&gr);

        // «Archivar ahora» usa lo que se ve en pantalla, aunque el automático esté apagado.
        let snapshot = self.snapshot();
        let (svc, now) = (service.clone(), self.now.clone());
        self.run.connect_clicked(move |b| {
            let mut c = svc.settings();
            snapshot(&mut c);
            svc.set_settings(&c);
            b.set_sensitive(false);
            now.set_subtitle("Archivando…");
            let (svc, b, row) = (svc.clone(), b.clone(), now.clone());
            gtk::glib::spawn_future_local(async move {
                let r = crate::run_bg({
                    let svc = svc.clone();
                    async move { svc.auto_archive_all().await }
                })
                .await;
                b.set_sensitive(true);
                match r {
                    Ok(n) => {
                        row.set_subtitle(&format!("Archivados: {n}. {}", pending(&svc)));
                        crate::labels::refresh_mail();
                    }
                    Err(e) => row.set_subtitle(&format!("Error: {e}")),
                }
            });
        });
    }

    /// Copia de los controles para leerlos desde un callback.
    fn snapshot(&self) -> impl Fn(&mut Config) + 'static {
        let p = Self {
            granularity: self.granularity.clone(),
            auto: self.auto.clone(),
            days: self.days.clone(),
            inbox: self.inbox.clone(),
            sent: self.sent.clone(),
            other: self.other.clone(),
            keep_unread: self.keep_unread.clone(),
            keep_flagged: self.keep_flagged.clone(),
            folders: self.folders.clone(),
            now: self.now.clone(),
            run: self.run.clone(),
        };
        move |c| p.apply(c)
    }

    pub fn apply(&self, c: &mut Config) {
        let a = &mut c.archive;
        a.granularity = GRANULARITIES
            .get(self.granularity.selected() as usize)
            .copied()
            .unwrap_or(ArchiveGranularity::Yearly);
        a.auto = self.auto.is_active();
        a.older_than_days = self.days.value() as u32;
        a.inbox = self.inbox.is_active();
        a.sent = self.sent.is_active();
        a.other_folders = self.other.is_active();
        a.keep_unread = self.keep_unread.is_active();
        a.keep_flagged = self.keep_flagged.is_active();
    }
}

fn pending(svc: &Service) -> String {
    match svc.auto_archive_pending() {
        Ok(0) => "Nada que archivar con los ajustes guardados".into(),
        Ok(n) => format!("{n} mensajes cumplen las condiciones guardadas"),
        Err(e) => format!("Error: {e}"),
    }
}
