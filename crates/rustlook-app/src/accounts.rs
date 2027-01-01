// SPDX-License-Identifier: GPL-3.0-or-later
//! Accounts window: view, edit and delete accounts.

use crate::icons::RowIcon;
use crate::{run_bg, show_main};
use adw::prelude::*;
use rustlook_core::{Account, Security};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::sync::Arc;

pub fn present(window: &adw::ApplicationWindow, service: &Arc<Service>) {
    let dialog =
        adw::PreferencesDialog::builder().title(tr("Accounts")).content_height(560).build();
    let page = adw::PreferencesPage::new();
    dialog.add(&page);
    let group = adw::PreferencesGroup::builder()
        .title(tr("Mail accounts"))
        .description(tr("Passwords are kept in the system keyring."))
        .build();
    page.add(&group);

    let accounts = service.store().accounts().unwrap_or_default();
    for a in &accounts {
        group.add(&account_row(window, service, &dialog, a));
    }
    {
        let add = gtk::Button::builder()
            .label(tr("Add account"))
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .margin_top(12)
            .build();
        let (w, s, d) = (window.clone(), service.clone(), dialog.clone());
        add.connect_clicked(move |_| {
            d.close();
            crate::account_dialog::present(&w, &s, None);
        });
        group.add(&add);
    }
    dialog.present(Some(window));
}

fn server_line(kind: &str, c: &rustlook_core::ServerConfig) -> String {
    let sec = match c.security {
        Security::Tls => "TLS",
        Security::Starttls => "STARTTLS",
    };
    trf!("{kind}: {}:{} ({sec}) · user {}", kind = kind, sec = sec, c.host, c.port, c.username)
}

fn account_row(
    window: &adw::ApplicationWindow,
    service: &Arc<Service>,
    dialog: &adw::PreferencesDialog,
    a: &Account,
) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder()
        .title(a.display_name.as_str())
        .subtitle(a.email.as_str())
        .build()
        .with_icon("avatar-default-symbolic");
    let servers = match &a.jmap {
        Some(j) if j.username.is_empty() => {
            vec![("mail-send-receive-symbolic", format!("JMAP: {}", j.host()))]
        }
        Some(j) => vec![(
            "mail-send-receive-symbolic",
            trf!("{kind}: {} · user {}", kind = "JMAP", j.host(), j.username),
        )],
        None => vec![
            ("mail-unread-symbolic", server_line(tr("IMAP incoming"), &a.imap)),
            ("mail-send-symbolic", server_line(tr("SMTP outgoing"), &a.smtp)),
        ],
    };
    for (icon, line) in servers {
        row.add_row(
            &adw::ActionRow::builder()
                .title(line)
                .css_classes(["property"])
                .build()
                .with_icon(icon),
        );
    }
    let folders = service.store().folders(a.id).map(|f| f.len()).unwrap_or(0);
    row.add_row(
        &adw::ActionRow::builder()
            .title(trf!("{folders} synced folders", folders = folders))
            .build()
            .with_icon("folder-symbolic"),
    );

    let edit = gtk::Button::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text(tr("Edit"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    {
        let (w, s, d, a) = (window.clone(), service.clone(), dialog.clone(), a.clone());
        edit.connect_clicked(move |_| {
            d.close();
            crate::account_dialog::present(&w, &s, Some(a.clone()));
        });
    }
    let delete = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(tr("Delete account"))
        .valign(gtk::Align::Center)
        .css_classes(["flat", "error"])
        .build();
    {
        let (w, s, d, a) = (window.clone(), service.clone(), dialog.clone(), a.clone());
        delete.connect_clicked(move |_| confirm_delete(&w, &s, &d, &a));
    }
    row.add_suffix(&edit);
    row.add_suffix(&delete);
    row
}

fn confirm_delete(
    window: &adw::ApplicationWindow,
    service: &Arc<Service>,
    dialog: &adw::PreferencesDialog,
    a: &Account,
) {
    let alert = adw::AlertDialog::builder()
        .heading(trf!("Delete {}?", a.email))
        .body(tr(
            "The downloaded mail and the password are deleted from this computer. Nothing is \
                deleted on the server.",
        ))
        .build();
    alert.add_responses(&[("cancel", tr("Cancel")), ("delete", tr("Delete"))]);
    alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");
    let (w, s, d, id) = (window.clone(), service.clone(), dialog.clone(), a.id);
    alert.connect_response(Some("delete"), move |_, _| {
        let (w, s, d) = (w.clone(), s.clone(), d.clone());
        gtk::glib::spawn_future_local(async move {
            let s2 = s.clone();
            let res =
                run_bg(async move { s2.remove_account(id).await.map_err(|e| e.to_string()) }).await;
            match res {
                Ok(()) => {
                    d.close();
                    show_main(&w, &s);
                }
                Err(e) => d.add_toast(adw::Toast::new(&trf!("Could not delete: {e}", e = e))),
            }
        });
    });
    alert.present(Some(dialog));
}
