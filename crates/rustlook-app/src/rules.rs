// SPDX-License-Identifier: GPL-3.0-or-later
//! Rules window: they filter new mail in the inbox.

use crate::icons::RowIcon;
use adw::prelude::*;
use rustlook_core::{Account, Folder, NewRule, Rule, RuleAction, RuleField};
use rustlook_i18n::{msg, tr, trf};
use rustlook_service::Service;
use std::sync::Arc;

const FIELDS: [(RuleField, &str); 3] = [
    (RuleField::From, msg!("Sender")),
    (RuleField::To, msg!("Recipient")),
    (RuleField::Subject, msg!("Subject")),
];
const ACTIONS: [(RuleAction, &str); 5] = [
    (RuleAction::Move, msg!("Move to a folder")),
    (RuleAction::Label, msg!("Apply label")),
    (RuleAction::MarkRead, msg!("Mark as read")),
    (RuleAction::Flag, msg!("Star")),
    (RuleAction::Delete, msg!("Move to the Trash")),
];

pub fn present(window: &adw::ApplicationWindow, service: &Arc<Service>) {
    let dialog = adw::PreferencesDialog::builder().title(tr("Rules")).content_height(620).build();
    let page = adw::PreferencesPage::new();
    dialog.add(&page);

    let list = adw::PreferencesGroup::builder()
        .title(tr("Rules"))
        .description(tr("Applied to new mail in the inbox when syncing."))
        .build();
    let rows = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.add(&rows);
    page.add(&list);
    refresh(&rows, service);

    // ---------- New rule ----------
    let form = adw::PreferencesGroup::builder().title(tr("New rule")).build();
    let accounts = service.store().accounts().unwrap_or_default();
    let name =
        adw::EntryRow::builder().title(tr("Name")).build().with_icon("text-x-generic-symbolic");
    let mut account_names = vec![tr("All accounts").to_string()];
    account_names.extend(accounts.iter().map(|a| a.email.clone()));
    let account = combo(tr("Account"), &account_names).with_icon("avatar-default-symbolic");
    let field = combo(tr("If the field"), &FIELDS.map(|f| tr(f.1).to_string()))
        .with_icon("edit-find-symbolic");
    let contains =
        adw::EntryRow::builder().title(tr("contains")).build().with_icon("insert-text-symbolic");
    let action =
        combo(tr("Then"), &ACTIONS.map(|a| tr(a.1).to_string())).with_icon("system-run-symbolic");
    let folder = combo(tr("Folder"), &[]).with_icon("folder-symbolic");
    let labels = service.store().labels().unwrap_or_default();
    let label = combo(tr("Label"), &labels.iter().map(|l| l.name.clone()).collect::<Vec<_>>())
        .with_icon("user-bookmarks-symbolic");
    for w in [
        name.upcast_ref::<gtk::Widget>(),
        account.upcast_ref(),
        field.upcast_ref(),
        contains.upcast_ref(),
        action.upcast_ref(),
        folder.upcast_ref(),
        label.upcast_ref(),
    ] {
        form.add(w);
    }
    let add = gtk::Button::builder()
        .label(tr("Add rule"))
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .margin_top(12)
        .build();
    form.add(&add);
    page.add(&form);

    // The folder only makes sense when moving, and depends on the account.
    let folders: std::rc::Rc<std::cell::RefCell<Vec<Folder>>> = Default::default();
    let update_folders = {
        let (svc, account, action, folder, folders, accounts, label) = (
            service.clone(),
            account.clone(),
            action.clone(),
            folder.clone(),
            folders.clone(),
            accounts.clone(),
            label.clone(),
        );
        move || {
            let acc = selected_account(&accounts, &account);
            let list =
                acc.map(|a| svc.store().folders(a.id).unwrap_or_default()).unwrap_or_default();
            let names: Vec<&str> = list.iter().map(|f| f.name.as_str()).collect();
            folder.set_model(Some(&gtk::StringList::new(&names)));
            *folders.borrow_mut() = list;
            let moving = ACTIONS[action.selected() as usize].0 == RuleAction::Move;
            folder.set_visible(moving);
            label.set_visible(ACTIONS[action.selected() as usize].0 == RuleAction::Label);
            folder.set_sensitive(acc.is_some());
            folder.set_subtitle(if acc.is_some() {
                ""
            } else {
                tr("Choose an account to move messages")
            });
        }
    };
    update_folders();
    {
        let f = update_folders.clone();
        account.connect_selected_notify(move |_| f());
        let f = update_folders;
        action.connect_selected_notify(move |_| f());
    }

    {
        let (svc, d, rows) = (service.clone(), dialog.clone(), rows.clone());
        add.connect_clicked(move |_| {
            let act = ACTIONS[action.selected() as usize].0;
            let rule = NewRule {
                name: name.text().to_string(),
                account_id: selected_account(&accounts, &account).map(|a| a.id),
                field: FIELDS[field.selected() as usize].0,
                contains: contains.text().to_string(),
                action: act,
                target_folder_id: if act == RuleAction::Move {
                    folders.borrow().get(folder.selected() as usize).map(|f| f.id)
                } else {
                    None
                },
                label_id: if act == RuleAction::Label {
                    labels.get(label.selected() as usize).map(|l| l.id)
                } else {
                    None
                },
            };
            let added = svc.store().add_rule(&rule);
            match added {
                Ok(_) => {
                    name.set_text("");
                    contains.set_text("");
                    refresh(&rows, &svc);
                    d.add_toast(adw::Toast::new(tr("Rule added")));
                }
                Err(e) => d.add_toast(adw::Toast::new(&e.to_string())),
            }
        });
    }
    dialog.present(Some(window));
}

fn combo(title: &str, items: &[String]) -> adw::ComboRow {
    let items: Vec<&str> = items.iter().map(String::as_str).collect();
    adw::ComboRow::builder().title(title).model(&gtk::StringList::new(&items)).build()
}

/// The combo's first option is "All accounts".
fn selected_account<'a>(accounts: &'a [Account], combo: &adw::ComboRow) -> Option<&'a Account> {
    (combo.selected() as usize).checked_sub(1).and_then(|i| accounts.get(i))
}

fn describe(service: &Service, r: &Rule) -> String {
    let field = FIELDS.iter().find(|f| f.0 == r.rule.field).map(|f| tr(f.1)).unwrap_or_default();
    let action = match r.rule.action {
        RuleAction::Move => {
            let folder = r.rule.target_folder_id.and_then(|id| service.store().folder(id).ok());
            trf!("move to {}", folder.map(|f| f.name).unwrap_or_else(|| "?".into()))
        }
        RuleAction::Label => {
            let label = r.rule.label_id.and_then(|id| service.store().label(id).ok());
            trf!("label “{}”", label.map(|l| l.name).unwrap_or_else(|| "?".into()))
        }
        a => ACTIONS.iter().find(|x| x.0 == a).map(|x| tr(x.1).to_lowercase()).unwrap_or_default(),
    };
    let account = match r.rule.account_id.and_then(|id| service.store().account(id).ok()) {
        Some(a) => a.email,
        None => tr("all accounts").into(),
    };
    trf!(
        "{field} contains “{}” → {action} ({account})",
        field = field,
        action = action,
        account = account,
        r.rule.contains
    )
}

fn refresh(rows: &gtk::ListBox, service: &Arc<Service>) {
    rows.remove_all();
    let rules = service.store().rules().unwrap_or_default();
    if rules.is_empty() {
        rows.append(
            &adw::ActionRow::builder()
                .title(tr("No rules yet"))
                .build()
                .with_icon("dialog-information-symbolic"),
        );
    }
    for r in rules {
        let row = adw::ActionRow::builder()
            .title(r.rule.name.as_str())
            .subtitle(describe(service, &r))
            .build()
            .with_icon(match r.rule.action {
                RuleAction::Move => "folder-symbolic",
                RuleAction::Label => "user-bookmarks-symbolic",
                RuleAction::MarkRead => "mail-read-symbolic",
                RuleAction::Flag => "starred-symbolic",
                RuleAction::Delete => "user-trash-symbolic",
            });
        let switch = gtk::Switch::builder().active(r.enabled).valign(gtk::Align::Center).build();
        let (svc, id) = (service.clone(), r.id);
        switch.connect_active_notify(move |s| {
            let _ = svc.store().set_rule_enabled(id, s.is_active());
        });
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text(tr("Delete rule"))
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (svc, rows2) = (service.clone(), rows.clone());
        delete.connect_clicked(move |_| {
            let _ = svc.store().delete_rule(id);
            refresh(&rows2, &svc);
        });
        row.add_suffix(&switch);
        row.add_suffix(&delete);
        rows.append(&row);
    }
}
