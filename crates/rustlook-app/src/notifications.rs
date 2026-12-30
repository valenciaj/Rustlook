// SPDX-License-Identifier: GPL-3.0-or-later
//! Desktop notifications, and Preferences → Notifications: what gives one, and the exceptions
//! (notification rules).

use crate::icons::RowIcon;
use crate::mail_view::display_name;
use crate::prefs_dialog::PrefsDialog;
use adw::prelude::*;
use gtk::gio;
use rustlook_core::config::Config;
use rustlook_core::{
    Account, Folder, NewNotificationRule, NotificationAction, NotificationKind, NotificationRule,
    Priority,
};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Shows a notification; clicking it brings the window to the front. Another one with the same
/// `id` replaces it.
pub fn show(id: &str, title: &str, body: Option<&str>, priority: gio::NotificationPriority) {
    show_for(id, title, body, priority, "app.activate");
}

/// Like [`show`], but clicking it runs `action`, of the application.
pub fn show_for(
    id: &str,
    title: &str,
    body: Option<&str>,
    priority: gio::NotificationPriority,
    action: &'static str,
) {
    // GLib has no notifications for Windows.
    #[cfg(windows)]
    if crate::tray::notify(title, body.unwrap_or_default(), priority, action) {
        return;
    }
    let Some(app) = gio::Application::default() else { return };
    let n = gio::Notification::new(title);
    // Not `None`: GLib complains about it.
    if body.is_some() {
        n.set_body(body);
    }
    n.set_icon(&gio::ThemedIcon::new(crate::APP_ID));
    n.set_priority(priority);
    n.set_default_action(action);
    app.send_notification(Some(id), &n);
}

/// `Urgent` if a rule asks for it; otherwise, `usual`.
pub fn priority(urgent: bool, usual: gio::NotificationPriority) -> gio::NotificationPriority {
    if urgent { gio::NotificationPriority::Urgent } else { usual }
}

/// Whether the ones that are not urgent are left out for now, because the window is in front.
pub fn held_back(service: &Service, widget: &impl IsA<gtk::Widget>) -> bool {
    let window = widget.root().and_downcast::<gtk::Window>();
    service.settings().notifications.only_when_inactive && window.is_some_and(|w| w.is_active())
}

// ---------------------------------------------------------------------------
// Preferences
// ---------------------------------------------------------------------------

pub struct Prefs {
    mail: adw::SwitchRow,
    inactive: adw::SwitchRow,
    news: adw::SwitchRow,
    tasks: adw::SwitchRow,
    snoozed: adw::SwitchRow,
    scheduled: adw::SwitchRow,
    follow_up: adw::SwitchRow,
    /// Shown in the General page.
    pub background: adw::SwitchRow,
    /// Also there.
    pub badge: adw::SwitchRow,
    events: crate::event_reminders::Prefs,
}

impl Prefs {
    pub fn build(dialog: &PrefsDialog, service: &Arc<Service>, c: &Config) -> Self {
        let page = adw::PreferencesPage::builder()
            .name("notifications")
            .title(tr("Notifications"))
            .icon_name("preferences-system-notifications-symbolic")
            .build();
        dialog.add(&page);
        let group = |title: &str| {
            let g = adw::PreferencesGroup::builder().title(title).build();
            page.add(&g);
            g
        };
        let switch =
            |g: &adw::PreferencesGroup, title: &str, subtitle: &str, icon: &str, on: bool| {
                let row = adw::SwitchRow::builder()
                    .title(title)
                    .subtitle(subtitle)
                    .active(on)
                    .build()
                    .with_icon(icon);
                g.add(&row);
                row
            };
        let what = group(tr("Notify about"));
        let p = Self {
            mail: switch(
                &what,
                tr("New mail"),
                tr("Unread, in the inbox and in your own folders"),
                "mail-unread-symbolic",
                c.notifications.enabled,
            ),
            tasks: switch(&what, tr("Tasks due"), "", "object-select-symbolic", c.tasks.notify_due),
            news: switch(&what, tr("News"), "", "application-rss+xml-symbolic", c.feeds.notify),
            snoozed: switch(
                &what,
                tr("Snoozed messages that come back"),
                "",
                "alarm-symbolic",
                c.snooze.notify,
            ),
            scheduled: switch(
                &what,
                tr("Scheduled messages sent"),
                tr("Failures are always notified"),
                "mail-send-symbolic",
                c.send_later.notify,
            ),
            follow_up: switch(
                &what,
                tr("Messages nobody has replied to"),
                tr("Those with “Remind me if nobody replies”"),
                "mail-replied-symbolic",
                c.follow_up.notify,
            ),
            events: crate::event_reminders::Prefs::new(&c.calendar),
            inactive: adw::SwitchRow::builder()
                .title(tr("Only with the window in the background"))
                .subtitle(tr("Mail and news, except the urgent ones"))
                .active(c.notifications.only_when_inactive)
                .build()
                .with_icon("focus-windows-symbolic"),
            background: crate::background::row(c),
            badge: crate::background::badge_row(c),
        };
        page.add(&p.events.group);
        rules(dialog, &page, service);
        let when = group(tr("When"));
        when.add(&p.inactive);
        p
    }

    pub fn apply(&self, c: &mut Config) {
        c.notifications.enabled = self.mail.is_active();
        c.notifications.only_when_inactive = self.inactive.is_active();
        c.feeds.notify = self.news.is_active();
        c.tasks.notify_due = self.tasks.is_active();
        c.snooze.notify = self.snoozed.is_active();
        c.send_later.notify = self.scheduled.is_active();
        c.follow_up.notify = self.follow_up.is_active();
        c.background.keep_running = self.background.is_active();
        c.background.unread_badge = self.badge.is_active();
        self.events.apply(c);
    }
}

fn combo(title: &str, icon: &str) -> adw::ComboRow {
    adw::ComboRow::builder().title(title).build().with_icon(icon)
}

fn fill(row: &adw::ComboRow, names: impl IntoIterator<Item = String>) {
    let names: Vec<String> = names.into_iter().collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    row.set_model(Some(&gtk::StringList::new(&names)));
}

/// Index in the list behind a combo whose first option is "any".
fn chosen(row: &adw::ComboRow) -> Option<usize> {
    (row.selected() as usize).checked_sub(1)
}

/// List of exceptions and form to add one. They are saved right away, like the mail rules.
fn rules(dialog: &PrefsDialog, page: &adw::PreferencesPage, service: &Arc<Service>) {
    let group = adw::PreferencesGroup::builder()
        .title(tr("Exceptions"))
        .description(tr(
            "They win over the switches above. If several match, the first one decides.",
        ))
        .build();
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    group.add(&list);
    page.add(&group);
    refresh(&list, service);

    let form = adw::PreferencesGroup::builder().title(tr("New exception")).build();
    page.add(&form);
    let (accounts, calendars, feeds) = {
        let store = service.store();
        (
            store.accounts().unwrap_or_default(),
            store.calendars().unwrap_or_default(),
            store.feeds().unwrap_or_default(),
        )
    };
    let any = |first: &str, names: Vec<String>| {
        std::iter::once(first.to_string()).chain(names).collect::<Vec<_>>()
    };
    let kind = combo(tr("Type"), "preferences-system-notifications-symbolic");
    fill(&kind, NotificationKind::ALL.map(|k| k.label().to_string()));
    let account = combo(tr("Account"), "avatar-default-symbolic");
    fill(&account, any(tr("All accounts"), accounts.iter().map(|a| a.email.clone()).collect()));
    let folder = combo(tr("Folder"), "folder-symbolic");
    let sender = adw::EntryRow::builder()
        .title(tr("Sender contains (empty: anyone)"))
        .build()
        .with_icon("system-users-symbolic");
    let priority = combo(tr("Priority"), "emblem-important-symbolic");
    fill(&priority, any(tr("Any"), Priority::ALL.map(|p| p.label().to_string()).to_vec()));
    let calendar = combo(tr("Calendar"), "x-office-calendar-symbolic");
    let names = calendars.iter().map(|c| c.calendar.name.clone()).collect();
    fill(&calendar, any(tr("All calendars"), names));
    let feed = combo(tr("Feed"), "application-rss+xml-symbolic");
    fill(&feed, any(tr("All feeds"), feeds.iter().map(|f| f.title.clone()).collect()));
    let action = combo(tr("Then"), "system-run-symbolic");
    action.set_subtitle(tr("Urgent ones are shown even with the window in front"));
    fill(&action, NotificationAction::ALL.map(|a| a.label().to_string()));
    for row in [
        kind.upcast_ref::<gtk::Widget>(),
        account.upcast_ref(),
        folder.upcast_ref(),
        sender.upcast_ref(),
        calendar.upcast_ref(),
        feed.upcast_ref(),
        priority.upcast_ref(),
        action.upcast_ref(),
    ] {
        form.add(row);
    }
    let add = gtk::Button::builder()
        .label(tr("Add exception"))
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .margin_top(12)
        .build();
    form.add(&add);

    // The folders are those of the chosen account.
    let folders: Rc<RefCell<Vec<Folder>>> = Rc::default();
    let update_folders = {
        let (svc, folder, folders) = (service.clone(), folder.clone(), folders.clone());
        let accounts = accounts.clone();
        move |account: &adw::ComboRow| {
            let account = chosen(account).and_then(|i| accounts.get(i));
            let own = account.map(|a| svc.store().folders(a.id).unwrap_or_default());
            let own = own.unwrap_or_default();
            let names = own.iter().map(display_name).collect();
            // Emptied first: changing the model selects the first option.
            folders.borrow_mut().clear();
            fill(&folder, any(tr("Any"), names));
            *folders.borrow_mut() = own;
            folder.set_sensitive(account.is_some());
            folder.set_subtitle(match account {
                Some(_) => "",
                None => tr("Choose an account first"),
            });
        }
    };
    update_folders(&account);
    account.connect_selected_notify(update_folders);

    // Each type has its own conditions.
    let show_fields = {
        let (account, folder, sender) = (account.clone(), folder.clone(), sender.clone());
        let (priority, calendar, feed) = (priority.clone(), calendar.clone(), feed.clone());
        move |kind: &adw::ComboRow| {
            use NotificationKind::*;
            let kind = NotificationKind::ALL[kind.selected() as usize];
            account.set_visible(kind == Mail);
            folder.set_visible(kind == Mail);
            sender.set_visible(kind == Mail);
            priority.set_visible(matches!(kind, Mail | Task));
            calendar.set_visible(matches!(kind, Event | Task));
            feed.set_visible(kind == News);
        }
    };
    show_fields(&kind);
    kind.connect_selected_notify(show_fields);

    let (svc, dialog) = (service.clone(), dialog.clone());
    add.connect_clicked(move |_| {
        let own: &[Account] = &accounts;
        let mut rule = NewNotificationRule {
            kind: NotificationKind::ALL[kind.selected() as usize],
            action: NotificationAction::ALL[action.selected() as usize],
            ..Default::default()
        };
        // Only what is in view: the rest may have been filled in for another type.
        if account.is_visible() {
            rule.account_id = chosen(&account).and_then(|i| own.get(i)).map(|a| a.id);
            rule.folder_id = chosen(&folder).and_then(|i| folders.borrow().get(i).map(|f| f.id));
            rule.sender = sender.text().trim().to_string();
        }
        if priority.is_visible() {
            rule.priority = chosen(&priority).and_then(|i| Priority::ALL.get(i).copied());
        }
        if calendar.is_visible() {
            rule.calendar_id = chosen(&calendar).and_then(|i| calendars.get(i)).map(|c| c.id);
        }
        if feed.is_visible() {
            rule.feed_id = chosen(&feed).and_then(|i| feeds.get(i)).map(|f| f.id);
        }
        let added = svc.store().add_notification_rule(&rule);
        match added {
            Ok(_) => {
                sender.set_text("");
                for row in [&account, &priority, &calendar, &feed] {
                    row.set_selected(0);
                }
                refresh(&list, &svc);
                dialog.add_toast(adw::Toast::new(tr("Exception added")));
            }
            Err(e) => dialog.add_toast(adw::Toast::new(&e.to_string())),
        }
    });
}

/// Conditions of a rule, for its row in the list.
fn describe(service: &Service, r: &NewNotificationRule) -> String {
    let store = service.store();
    let gone = || "?".to_string();
    let mut parts = Vec::new();
    // The folder says enough only next to its account.
    let folder = r.folder_id.map(|id| store.folder(id).ok());
    let account = r.account_id.or(folder.as_ref().and_then(|f| Some(f.as_ref()?.account_id)));
    if let Some(id) = account {
        parts.push(store.account(id).map(|a| a.email).unwrap_or_else(|_| gone()));
    }
    if let Some(f) = folder {
        parts.push(trf!("folder {}", f.as_ref().map(display_name).unwrap_or_else(gone)));
    }
    if !r.sender.is_empty() {
        parts.push(trf!("sender “{}”", r.sender));
    }
    if let Some(id) = r.calendar_id {
        let name = store.calendar(id).map(|c| c.calendar.name).unwrap_or_else(|_| gone());
        parts.push(trf!("calendar {name}", name = name));
    }
    if let Some(id) = r.feed_id {
        parts.push(store.feed(id).map(|f| f.title).unwrap_or_else(|_| gone()));
    }
    if let Some(p) = r.priority {
        parts.push(trf!("{} priority", p.label().to_lowercase()));
    }
    if parts.is_empty() {
        parts.push(tr("All of them").to_string());
    }
    parts.join(" · ")
}

fn refresh(list: &gtk::ListBox, service: &Arc<Service>) {
    list.remove_all();
    let rules = service.store().notification_rules().unwrap_or_default();
    if rules.is_empty() {
        list.append(
            &adw::ActionRow::builder()
                .title(tr("No exceptions"))
                .subtitle(tr("For example: urgent if it is from your boss, nothing from a folder"))
                .build()
                .with_icon("dialog-information-symbolic"),
        );
    }
    for (i, r) in rules.iter().enumerate() {
        list.append(&row(list, service, r, i));
    }
}

fn row(
    list: &gtk::ListBox,
    service: &Arc<Service>,
    r: &NotificationRule,
    position: usize,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(format!("{}: {}", r.rule.kind.label(), r.rule.action.label().to_lowercase()))
        .subtitle(describe(service, &r.rule))
        .build()
        .with_icon(match r.rule.action {
            NotificationAction::Notify => "preferences-system-notifications-symbolic",
            NotificationAction::Urgent => "emblem-important-symbolic",
            NotificationAction::Mute => "notifications-disabled-symbolic",
        });
    let button = |icon: &str, tooltip: &str| {
        gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build()
    };
    let id = r.id;
    if position > 0 {
        let up = button("go-up-symbolic", tr("Move up"));
        let (svc, list) = (service.clone(), list.clone());
        up.connect_clicked(move |_| {
            let _ = svc.store().move_notification_rule(id, position - 1);
            refresh(&list, &svc);
        });
        row.add_suffix(&up);
    }
    let switch = gtk::Switch::builder().active(r.enabled).valign(gtk::Align::Center).build();
    let svc = service.clone();
    switch.connect_active_notify(move |s| {
        let _ = svc.store().set_notification_rule_enabled(id, s.is_active());
    });
    row.add_suffix(&switch);
    let delete = button("user-trash-symbolic", tr("Delete exception"));
    let (svc, list) = (service.clone(), list.clone());
    delete.connect_clicked(move |_| {
        let _ = svc.store().delete_notification_rule(id);
        refresh(&list, &svc);
    });
    row.add_suffix(&delete);
    row
}
