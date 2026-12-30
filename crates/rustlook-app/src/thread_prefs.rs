// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences > Receiving and reading > Conversations.

use crate::icons::RowIcon;
use adw::prelude::*;
use rustlook_core::config::Config;
use rustlook_i18n::tr;

pub struct ThreadPrefs {
    pub group: adw::PreferencesGroup,
    enabled: adw::SwitchRow,
    by_subject: adw::SwitchRow,
    other_folders: adw::SwitchRow,
    newest_first: adw::SwitchRow,
    nested: adw::SwitchRow,
    expanded: adw::ComboRow,
}

fn switch(title: &str, subtitle: &str, active: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build()
}

impl ThreadPrefs {
    pub fn new(c: &Config) -> Self {
        let t = &c.threads;
        let p = Self {
            group: adw::PreferencesGroup::builder().title(tr("Conversations")).build(),
            enabled: switch(
                tr("Group into conversations"),
                tr("One row per thread, with the newest message"),
                t.enabled,
            )
            .with_icon("mail-reply-all-symbolic"),
            by_subject: switch(
                tr("Also group by subject"),
                tr("Joins “Re: Report” with “Report” even if the reply headers are missing"),
                t.by_subject,
            )
            .with_icon("insert-text-symbolic"),
            other_folders: switch(
                tr("Include other folders"),
                tr("The conversation also shows your replies in Sent"),
                t.other_folders,
            )
            .with_icon("folder-symbolic"),
            newest_first: switch(
                tr("Newest on top"),
                tr("Conversation order in the reader"),
                t.newest_first,
            )
            .with_icon("view-sort-descending-symbolic"),
            nested: switch(
                tr("Nested view"),
                tr("Expands each thread in the list as a reply tree"),
                t.nested,
            )
            .with_icon("format-indent-more-symbolic"),
            expanded: adw::ComboRow::builder()
                .title(tr("Show nested messages"))
                .subtitle(tr("The arrow of each conversation changes only that one"))
                .model(&gtk::StringList::new(&[tr("Collapsed"), tr("Expanded")]))
                .selected(u32::from(t.expanded))
                .build()
                .with_icon("view-list-bullet-symbolic"),
        };
        let rows: [&gtk::Widget; 6] = [
            p.enabled.upcast_ref(),
            p.nested.upcast_ref(),
            p.expanded.upcast_ref(),
            p.by_subject.upcast_ref(),
            p.other_folders.upcast_ref(),
            p.newest_first.upcast_ref(),
        ];
        for r in rows {
            p.group.add(r);
        }
        let update = {
            let (enabled, nested, expanded) =
                (p.enabled.clone(), p.nested.clone(), p.expanded.clone());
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
        c.threads.expanded = self.expanded.selected() == 1;
    }
}
