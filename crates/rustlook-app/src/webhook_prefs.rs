// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → REST API → Webhooks: the list and the dialog to edit each one.

use crate::icons::RowIcon;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::{NewWebhook, WEBHOOK_GROUPS, Webhook, WebhookAccounts, WebhookDetail};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::rc::Rc;
use std::sync::Arc;

/// Icon of each group of [`WEBHOOK_GROUPS`].
const ICONS: [&str; WEBHOOK_GROUPS.len()] = [
    "mail-unread-symbolic",
    "x-office-calendar-symbolic",
    "object-select-symbolic",
    "x-office-address-book-symbolic",
    "application-rss+xml-symbolic",
    "avatar-default-symbolic",
    "preferences-system-symbolic",
];

pub fn add_to(page: &adw::PreferencesPage, dialog: &adw::PreferencesDialog, svc: &Arc<Service>) {
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(tr("Add webhook"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let group = adw::PreferencesGroup::builder()
        .title(tr("Webhooks"))
        .description(tr(
            "Rustlook sends a JSON to the addresses you choose when something happens. That data \
                leaves this computer.",
        ))
        .header_suffix(&add)
        .build();
    let list = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    group.add(&list);
    page.add(&group);
    refresh(&list, dialog, svc);
    let (list, dialog, svc) = (list.downgrade(), dialog.downgrade(), svc.clone());
    add.connect_clicked(move |_| {
        if let (Some(list), Some(dialog)) = (list.upgrade(), dialog.upgrade()) {
            edit(&list, &dialog, &svc, None);
        }
    });
}

fn title(w: &Webhook) -> String {
    if !w.webhook.name.is_empty() {
        return w.webhook.name.clone();
    }
    // Without the path, which often contains a key.
    let rest = w.webhook.url.split_once("://").map_or(w.webhook.url.as_str(), |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.rsplit('@').next().unwrap_or(host).to_string()
}

fn status(w: &Webhook) -> String {
    let mut parts = Vec::new();
    if !w.webhook.enabled {
        parts.push(tr("Off").to_string());
    }
    if let Some(a) = &w.last_attempt {
        let when = a.at.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M");
        parts.push(match &a.error {
            Some(e) => trf!("Failed on {when}: {e}", when = when, e = e),
            None => trf!("Last sent: {when}", when = when),
        });
    }
    if w.pending > 0 {
        parts.push(trf!("waiting: {n}", n = w.pending));
    }
    if parts.is_empty() {
        parts.push(tr("Nothing sent yet").into());
    }
    parts.join(" · ")
}

fn refresh(list: &gtk::ListBox, dialog: &adw::PreferencesDialog, svc: &Arc<Service>) {
    list.remove_all();
    let all = svc.store().webhooks().unwrap_or_default();
    list.set_visible(!all.is_empty());
    for w in all {
        let failed = w.last_attempt.as_ref().is_some_and(|a| !a.ok);
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(title(&w))
            .subtitle(status(&w))
            .activatable(true)
            .build()
            .with_icon(if failed { "dialog-warning-symbolic" } else { "send-to-symbolic" });
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let (weak_list, dialog, svc) = (list.downgrade(), dialog.downgrade(), svc.clone());
        row.connect_activated(move |_| {
            let (Some(list), Some(dialog)) = (weak_list.upgrade(), dialog.upgrade()) else {
                return;
            };
            // As it is now: it may have changed since the list was drawn.
            let now = svc.store().webhook(w.id);
            match now {
                Ok(w) => edit(&list, &dialog, &svc, Some(w)),
                Err(_) => refresh(&list, &dialog, &svc),
            }
        });
        list.append(&row);
    }
}

fn switch(title: &str, active: bool) -> adw::SwitchRow {
    adw::SwitchRow::builder().use_markup(false).title(title).active(active).build()
}

/// Rows to choose which accounts it is limited to.
struct Accounts {
    group: adw::PreferencesGroup,
    all: adw::SwitchRow,
    mail: Vec<(i64, adw::SwitchRow)>,
    dav: Vec<(i64, adw::SwitchRow)>,
}

impl Accounts {
    fn new(svc: &Service, chosen: Option<&WebhookAccounts>) -> Self {
        let group = adw::PreferencesGroup::builder().title(tr("Accounts")).build();
        let all = adw::SwitchRow::builder()
            .title(tr("All accounts"))
            .subtitle(tr("Also what is kept only on this computer, such as the local calendar"))
            .active(chosen.is_none())
            .build()
            .with_icon("system-users-symbolic");
        group.add(&all);
        let row = |name: &str, icon: &str, on: bool| {
            let row = switch(name, on).with_icon(icon);
            all.bind_property("active", &row, "visible").invert_boolean().sync_create().build();
            group.add(&row);
            row
        };
        let has = |ids: fn(&WebhookAccounts) -> &Vec<i64>, id: i64| {
            chosen.is_some_and(|c| ids(c).contains(&id))
        };
        let mail = svc.store().accounts().unwrap_or_default();
        let mail = mail
            .iter()
            .map(|a| (a.id, row(&a.email, "mail-unread-symbolic", has(|c| &c.mail, a.id))))
            .collect();
        let dav = svc.dav_accounts().unwrap_or_default();
        let dav = dav
            .iter()
            // The others go with their mail account, unless chosen on their own with the API.
            .filter(|a| a.mail_account_id.is_none() || has(|c| &c.dav, a.id))
            .map(|a| (a.id, row(&a.name, "x-office-calendar-symbolic", has(|c| &c.dav, a.id))))
            .collect();
        Self { group, all, mail, dav }
    }

    fn chosen(&self) -> Option<WebhookAccounts> {
        let on = |rows: &[(i64, adw::SwitchRow)]| {
            rows.iter().filter(|(_, r)| r.is_active()).map(|(id, _)| *id).collect()
        };
        (!self.all.is_active())
            .then(|| WebhookAccounts { mail: on(&self.mail), dav: on(&self.dav) })
    }
}

/// One row for each group of events, which opens to choose among them.
fn event_rows(group: &adw::PreferencesGroup, chosen: &[String]) -> Vec<(String, adw::SwitchRow)> {
    let mut rows = Vec::new();
    for ((name, events), icon) in WEBHOOK_GROUPS.into_iter().zip(ICONS) {
        let expander = adw::ExpanderRow::builder().title(tr(name)).build().with_icon(icon);
        let mut here = Vec::new();
        for (event, label) in events {
            let row = switch(tr(label), chosen.iter().any(|c| c == event));
            row.set_subtitle(event);
            expander.add_row(&row);
            here.push(row.clone());
            rows.push((event.to_string(), row));
        }
        let count = {
            let (expander, here) = (expander.downgrade(), here.clone());
            move || {
                let Some(expander) = expander.upgrade() else { return };
                let on = here.iter().filter(|r| r.is_active()).count();
                expander.set_subtitle(&trf!("{on} of {total}", on = on, total = here.len()));
            }
        };
        count();
        for r in &here {
            let count = count.clone();
            r.connect_active_notify(move |_| count());
        }
        group.add(&expander);
    }
    rows
}

fn edit(
    list: &gtk::ListBox,
    parent: &adw::PreferencesDialog,
    svc: &Arc<Service>,
    existing: Option<Webhook>,
) {
    let old = existing.as_ref().map(|w| w.webhook.clone()).unwrap_or_else(|| NewWebhook {
        name: String::new(),
        url: String::new(),
        enabled: true,
        events: vec!["mail.received".into()],
        accounts: None,
        detail: WebhookDetail::default(),
    });
    let page = adw::PreferencesPage::new();
    let main = adw::PreferencesGroup::new();
    let name = adw::EntryRow::builder()
        .title(tr("Name (optional)"))
        .text(old.name.as_str())
        .build()
        .with_icon("text-x-generic-symbolic");
    let url = adw::EntryRow::builder()
        .title(tr("Address (https://…)"))
        .text(old.url.as_str())
        .build()
        .with_icon("network-server-symbolic");
    url.set_input_purpose(gtk::InputPurpose::Url);
    let enabled = adw::SwitchRow::builder()
        .title(tr("Enabled"))
        .active(old.enabled)
        .build()
        .with_icon("system-shutdown-symbolic");
    let detail = adw::ComboRow::builder()
        .title(tr("What is sent"))
        .subtitle(tr(
            "Minimum: what happened and when, without names. Whoever runs that address can read it",
        ))
        .model(&gtk::StringList::new(&WebhookDetail::ALL.map(WebhookDetail::label)))
        .build()
        .with_icon("dialog-password-symbolic");
    let level = WebhookDetail::ALL.iter().position(|d| *d == old.detail).unwrap_or(0);
    detail.set_selected(level as u32);
    main.add(&name);
    main.add(&url);
    main.add(&enabled);
    main.add(&detail);
    page.add(&main);

    let events = adw::PreferencesGroup::builder().title(tr("Events")).build();
    let event_rows = event_rows(&events, &old.events);
    page.add(&events);
    let accounts = Accounts::new(svc, old.accounts.as_ref());
    page.add(&accounts.group);

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&page));
    let header = adw::HeaderBar::new();
    let save = gtk::Button::builder()
        .label(if existing.is_some() { tr("Save") } else { tr("Create") })
        .css_classes(["suggested-action"])
        .build();
    header.pack_end(&save);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&toasts));
    let dialog = adw::Dialog::builder()
        .title(if existing.is_some() { tr("Edit webhook") } else { tr("New webhook") })
        .content_width(520)
        .content_height(640)
        .child(&view)
        .build();
    let done = {
        let (list, parent, svc) = (list.downgrade(), parent.downgrade(), svc.clone());
        Rc::new(move || {
            if let (Some(list), Some(parent)) = (list.upgrade(), parent.upgrade()) {
                refresh(&list, &parent, &svc);
            }
        })
    };

    if let Some(w) = &existing {
        page.add(&checks(svc, w.id, &toasts));
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Delete webhook"))
            .css_classes(["destructive-action"])
            .build();
        header.pack_start(&delete);
        let (svc, d, toasts, id) = (svc.clone(), dialog.downgrade(), toasts.clone(), w.id);
        delete.connect_clicked(move |_| {
            let deleted = svc.store().delete_webhook(id);
            match deleted {
                Ok(()) | Err(rustlook_store::Error::NotFound) => {
                    if let Some(d) = d.upgrade() {
                        d.close();
                    }
                }
                Err(e) => toasts.add_toast(adw::Toast::new(&e.to_string())),
            }
        });
    }
    // Also after a test, which changes the state shown in the list.
    dialog.connect_closed(move |_| done());

    let (svc, d, parent_weak) = (svc.clone(), dialog.downgrade(), parent.downgrade());
    let (first, id) = (url.clone(), existing.map(|w| w.id));
    save.connect_clicked(move |_| {
        let new = NewWebhook {
            name: name.text().into(),
            url: url.text().into(),
            enabled: enabled.is_active(),
            events: event_rows
                .iter()
                .filter(|(_, r)| r.is_active())
                .map(|(e, _)| e.clone())
                .collect(),
            accounts: accounts.chosen(),
            detail: WebhookDetail::ALL[detail.selected() as usize],
        };
        let saved = match id {
            Some(id) => svc.update_webhook(id, new, None).map(|_| ()),
            None => svc.add_webhook(new, None).map(|_| ()),
        };
        match saved {
            Ok(()) => {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
                if let Some(p) = parent_weak.upgrade().filter(|_| id.is_none()) {
                    p.add_toast(adw::Toast::new(tr(
                        "Created. Open it to test it or to copy its signing key",
                    )));
                }
            }
            Err(e) => toasts.add_toast(adw::Toast::new(&e.to_string())),
        }
    });
    dialog.present(Some(parent));
    dialog.set_focus(Some(&first));
}

/// Test and signing key of a webhook that already exists.
fn checks(svc: &Arc<Service>, id: i64, toasts: &adw::ToastOverlay) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(tr("Checks")).build();
    let test = adw::ActionRow::builder()
        .title(tr("Send a test"))
        .subtitle(tr("To the saved address"))
        .build()
        .with_icon("send-to-symbolic");
    let send = gtk::Button::builder().label(tr("Send")).valign(gtk::Align::Center).build();
    test.add_suffix(&send);
    group.add(&test);
    let key = adw::ActionRow::builder()
        .title(tr("Signing key"))
        .subtitle(tr("With it, the receiver can check that the messages come from Rustlook"))
        .build()
        .with_icon("security-high-symbolic");
    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text(tr("Copy"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    key.add_suffix(&copy);
    group.add(&key);

    let (s, t) = (svc.clone(), toasts.clone());
    send.connect_clicked(move |b| {
        b.set_sensitive(false);
        let (s, t, b) = (s.clone(), t.clone(), b.clone());
        glib::spawn_future_local(async move {
            let r = crate::run_bg(async move { s.test_webhook(id).await }).await;
            b.set_sensitive(true);
            let message = match r.map(|a| a.error) {
                Ok(None) => tr("Test received").to_string(),
                Ok(Some(e)) => trf!("The test failed: {e}", e = e),
                Err(e) => trf!("The test failed: {e}", e = e),
            };
            let toast = adw::Toast::new(&message);
            toast.set_use_markup(false);
            t.add_toast(toast);
        });
    });
    let (s, t) = (svc.clone(), toasts.clone());
    copy.connect_clicked(move |b| {
        let secret = s.store().webhook_secret(id);
        match secret {
            Ok(secret) => {
                b.clipboard().set_text(&secret);
                t.add_toast(adw::Toast::new(tr("Key copied")));
            }
            Err(e) => t.add_toast(adw::Toast::new(&e.to_string())),
        }
    });
    group
}
