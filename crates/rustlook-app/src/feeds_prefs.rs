// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → News: every setting of `[feeds]` in config.toml.

use crate::icons::RowIcon;
use adw::prelude::*;
use rustlook_core::config::{Config, FeedOpen};
use rustlook_i18n::tr;

pub struct FeedsPrefs {
    update: adw::SpinRow,
    on_start: adw::SwitchRow,
    keep_days: adw::SpinRow,
    keep_unread: adw::SwitchRow,
    max_items: adw::SpinRow,
    open_as: adw::ComboRow,
    images: adw::SwitchRow,
    mark_read: adw::SwitchRow,
    notify: adw::SwitchRow,
}

fn spin(title: &str, subtitle: &str, max: f64, step: f64, value: u32) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(0.0, max, step);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_value(f64::from(value));
    row
}

fn switch(title: &str, subtitle: &str, active: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build()
}

pub fn page(dialog: &adw::PreferencesDialog, c: &Config) -> FeedsPrefs {
    let f = &c.feeds;
    let open_as = adw::ComboRow::builder()
        .title(tr("When opening a news item"))
        .subtitle(tr("Press W to switch on each item"))
        .model(&gtk::StringList::new(&[tr("Show the summary"), tr("Show the web page")]))
        .selected(match f.open_as {
            FeedOpen::Summary => 0,
            FeedOpen::WebPage => 1,
        })
        .build()
        .with_icon("web-browser-symbolic");
    let p = FeedsPrefs {
        update: spin(
            tr("Check every (minutes)"),
            tr("0: only with the button. Each feed can have its own in its properties"),
            7.0 * 24.0 * 60.0,
            5.0,
            f.update_minutes,
        )
        .with_icon("view-refresh-symbolic"),
        on_start: switch(tr("Check at startup"), "", f.check_on_start)
            .with_icon("media-playback-start-symbolic"),
        keep_days: spin(
            tr("Keep news for (days)"),
            tr("0: forever. Starred items are never deleted"),
            3650.0,
            1.0,
            f.keep_days,
        )
        .with_icon("document-open-recent-symbolic"),
        keep_unread: switch(
            tr("Do not delete unread items"),
            tr("Even when their days are up"),
            f.keep_unread,
        )
        .with_icon("mail-unread-symbolic"),
        max_items: spin(
            tr("Maximum items per feed"),
            tr("0: no limit. Starred items do not count"),
            100_000.0,
            50.0,
            f.max_items,
        )
        .with_icon("view-list-symbolic"),
        open_as,
        images: switch(
            tr("Load images"),
            tr("In the summary. The feed's website can tell that you have read it"),
            f.remote_images,
        )
        .with_icon("image-x-generic-symbolic"),
        mark_read: switch(tr("Mark news as read when opened"), "", f.mark_read_on_open)
            .with_icon("mail-read-symbolic"),
        notify: switch(
            tr("Notify about new items"),
            tr("With the window in the background"),
            f.notify,
        )
        .with_icon("preferences-system-notifications-symbolic"),
    };
    let page = adw::PreferencesPage::builder()
        .title(tr("News"))
        .icon_name("application-rss+xml-symbolic")
        .build();
    let group = |title: &str, rows: &[&gtk::Widget]| {
        let g = adw::PreferencesGroup::builder().title(title).build();
        for r in rows {
            g.add(*r);
        }
        page.add(&g);
    };
    group(tr("Checking"), &[p.update.upcast_ref(), p.on_start.upcast_ref(), p.notify.upcast_ref()]);
    group(
        tr("Reading"),
        &[p.open_as.upcast_ref(), p.images.upcast_ref(), p.mark_read.upcast_ref()],
    );
    group(
        tr("Save"),
        &[p.keep_days.upcast_ref(), p.keep_unread.upcast_ref(), p.max_items.upcast_ref()],
    );
    let dep = p.keep_unread.clone();
    dep.set_sensitive(f.keep_days > 0);
    p.keep_days.connect_value_notify(move |s| dep.set_sensitive(s.value() > 0.0));
    dialog.add(&page);
    p
}

impl FeedsPrefs {
    pub fn apply(&self, c: &mut Config) {
        let n = |s: &adw::SpinRow| s.value() as u32;
        let f = &mut c.feeds;
        f.update_minutes = n(&self.update);
        f.check_on_start = self.on_start.is_active();
        f.keep_days = n(&self.keep_days);
        f.keep_unread = self.keep_unread.is_active();
        f.max_items = n(&self.max_items);
        f.open_as =
            if self.open_as.selected() == 1 { FeedOpen::WebPage } else { FeedOpen::Summary };
        f.remote_images = self.images.is_active();
        f.mark_read_on_open = self.mark_read.is_active();
        f.notify = self.notify.is_active();
    }
}
