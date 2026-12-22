// SPDX-License-Identifier: GPL-3.0-or-later
//! Ventana de Reglas: filtran el correo nuevo de la bandeja de entrada.

use adw::prelude::*;
use rustlook_core::{Account, Folder, NewRule, Rule, RuleAction, RuleField};
use rustlook_service::Service;
use std::sync::Arc;

const FIELDS: [(RuleField, &str); 3] = [
    (RuleField::From, "Remitente"),
    (RuleField::To, "Destinatario"),
    (RuleField::Subject, "Asunto"),
];
const ACTIONS: [(RuleAction, &str); 5] = [
    (RuleAction::Move, "Mover a una carpeta"),
    (RuleAction::Label, "Poner etiqueta"),
    (RuleAction::MarkRead, "Marcar como leído"),
    (RuleAction::Flag, "Destacar"),
    (RuleAction::Delete, "Mover a la Papelera"),
];

pub fn present(window: &adw::ApplicationWindow, service: &Arc<Service>) {
    let dialog = adw::PreferencesDialog::builder().title("Reglas").content_height(620).build();
    let page = adw::PreferencesPage::new();
    dialog.add(&page);

    let list = adw::PreferencesGroup::builder()
        .title("Reglas")
        .description("Se aplican al correo nuevo de la bandeja de entrada al sincronizar.")
        .build();
    let rows = gtk::ListBox::builder()
        .css_classes(["boxed-list"])
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.add(&rows);
    page.add(&list);
    refresh(&rows, service);

    // ---------- Nueva regla ----------
    let form = adw::PreferencesGroup::builder().title("Nueva regla").build();
    let accounts = service.store().accounts().unwrap_or_default();
    let name = adw::EntryRow::builder().title("Nombre").build();
    let mut account_names = vec!["Todas las cuentas".to_string()];
    account_names.extend(accounts.iter().map(|a| a.email.clone()));
    let account = combo("Cuenta", &account_names);
    let field = combo("Si el campo", &FIELDS.map(|f| f.1.to_string()));
    let contains = adw::EntryRow::builder().title("contiene").build();
    let action = combo("Entonces", &ACTIONS.map(|a| a.1.to_string()));
    let folder = combo("Carpeta", &[]);
    let labels = service.store().labels().unwrap_or_default();
    let label = combo("Etiqueta", &labels.iter().map(|l| l.name.clone()).collect::<Vec<_>>());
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
        .label("Añadir regla")
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .margin_top(12)
        .build();
    form.add(&add);
    page.add(&form);

    // La carpeta solo tiene sentido al mover, y depende de la cuenta.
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
            folder.set_subtitle(if acc.is_some() { "" } else { "Elige una cuenta para mover" });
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
                    d.add_toast(adw::Toast::new("Regla añadida"));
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

/// La primera opción del combo es «Todas las cuentas».
fn selected_account<'a>(accounts: &'a [Account], combo: &adw::ComboRow) -> Option<&'a Account> {
    (combo.selected() as usize).checked_sub(1).and_then(|i| accounts.get(i))
}

fn describe(service: &Service, r: &Rule) -> String {
    let field = FIELDS.iter().find(|f| f.0 == r.rule.field).map(|f| f.1).unwrap_or_default();
    let action = match r.rule.action {
        RuleAction::Move => {
            let folder = r.rule.target_folder_id.and_then(|id| service.store().folder(id).ok());
            format!("mover a {}", folder.map(|f| f.name).unwrap_or_else(|| "?".into()))
        }
        RuleAction::Label => {
            let label = r.rule.label_id.and_then(|id| service.store().label(id).ok());
            format!("etiqueta «{}»", label.map(|l| l.name).unwrap_or_else(|| "?".into()))
        }
        a => ACTIONS.iter().find(|x| x.0 == a).map(|x| x.1.to_lowercase()).unwrap_or_default(),
    };
    let account = match r.rule.account_id.and_then(|id| service.store().account(id).ok()) {
        Some(a) => a.email,
        None => "todas las cuentas".into(),
    };
    format!("{field} contiene «{}» → {action} ({account})", r.rule.contains)
}

fn refresh(rows: &gtk::ListBox, service: &Arc<Service>) {
    rows.remove_all();
    let rules = service.store().rules().unwrap_or_default();
    if rules.is_empty() {
        rows.append(&adw::ActionRow::builder().title("Aún no hay reglas").build());
    }
    for r in rules {
        let row = adw::ActionRow::builder()
            .title(r.rule.name.as_str())
            .subtitle(describe(service, &r))
            .build();
        let switch = gtk::Switch::builder().active(r.enabled).valign(gtk::Align::Center).build();
        let (svc, id) = (service.clone(), r.id);
        switch.connect_active_notify(move |s| {
            let _ = svc.store().set_rule_enabled(id, s.is_active());
        });
        let delete = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Borrar regla")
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
