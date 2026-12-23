// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → General → Archive: subfolders by date and automatic archiving.

use crate::icons::RowIcon;
use adw::prelude::*;
use rustlook_core::config::{ArchiveConfig, ArchiveGranularity, Config};
use rustlook_i18n::{tr, trc, trf};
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
    /// Creates the controls; [`Self::attach`] puts them on the page.
    pub fn new(c: &ArchiveConfig, service: &Arc<Service>) -> Self {
        let granularity = adw::ComboRow::builder()
            .title(tr("Subfolders"))
            .subtitle(tr("By message date: Archive/2025 or Archive/2025/2025-03"))
            .model(&gtk::StringList::new(&[tr("None"), tr("By year"), tr("By year and month")]))
            .selected(GRANULARITIES.iter().position(|g| *g == c.granularity).unwrap_or(1) as u32)
            .build()
            .with_icon("folder-new-symbolic");
        let auto = adw::SwitchRow::builder()
            .title(tr("Archive automatically"))
            .subtitle(tr("Moves old messages to the archive when syncing"))
            .active(c.auto)
            .build()
            .with_icon("folder-download-symbolic");
        let days =
            adw::SpinRow::with_range(1.0, 3650.0, 1.0).with_icon("document-open-recent-symbolic");
        days.set_title(tr("Older than (days)"));
        days.set_value(f64::from(c.older_than_days));
        let check = |label: &str, on: bool| {
            gtk::CheckButton::builder().label(label).active(on).valign(gtk::Align::Center).build()
        };
        let (inbox, sent, other) = (
            check(trc("short", "Inbox"), c.inbox),
            check(tr("Sent"), c.sent),
            check(tr("Your own"), c.other_folders),
        );
        let folders = adw::ActionRow::builder()
            .title(tr("Folders"))
            .subtitle(tr("“Your own”: the ones you created (never trash, junk or drafts)"))
            .build()
            .with_icon("folder-symbolic");
        for b in [&inbox, &sent, &other] {
            folders.add_suffix(b);
        }
        let keep_unread = adw::SwitchRow::builder()
            .title(tr("Keep unread messages"))
            .active(c.keep_unread)
            .build()
            .with_icon("mail-unread-symbolic");
        let keep_flagged = adw::SwitchRow::builder()
            .title(tr("Keep starred messages"))
            .active(c.keep_flagged)
            .build()
            .with_icon("starred-symbolic");
        let now = adw::ActionRow::builder()
            .title(tr("Archive now"))
            .subtitle(pending(service))
            .build()
            .with_icon("system-run-symbolic");
        let run = gtk::Button::builder()
            .label(tr("Archive old mail now"))
            .valign(gtk::Align::Center)
            .build();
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

    /// Adds the "Archive" group to the page.
    pub fn attach(&self, page: &adw::PreferencesPage, service: &Arc<Service>) {
        let gr = adw::PreferencesGroup::builder()
            .title(tr("Archive"))
            .description(tr(
                "Archiving takes the message to its account's archive folder. Automatic \
                    archiving does it by itself with old mail on every sync.",
            ))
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

        // "Archive now" uses what is on screen, even if automatic archiving is off.
        let snapshot = self.snapshot();
        let (svc, now) = (service.clone(), self.now.clone());
        self.run.connect_clicked(move |b| {
            let mut c = svc.settings();
            snapshot(&mut c);
            svc.set_settings(&c);
            b.set_sensitive(false);
            now.set_subtitle(tr("Archiving…"));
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
                        row.set_subtitle(&trf!("Archived: {n}. {}", n = n, pending(&svc)));
                        crate::labels::refresh_mail();
                    }
                    Err(e) => row.set_subtitle(&format!("Error: {e}")),
                }
            });
        });
    }

    /// Copy of the controls to read them from a callback.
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
        Ok(0) => tr("Nothing to archive with the saved settings").into(),
        Ok(n) => trf!("{n} messages match the saved conditions", n = n),
        Err(e) => format!("Error: {e}"),
    }
}
