// SPDX-License-Identifier: GPL-3.0-or-later
//! Reglas contra un IMAP real. Se salta si no se define `RUSTLOOK_TEST_IMAP`.

use rustlook_core::{
    FolderRole, NewAccount, NewRule, RuleAction, RuleField, Security, ServerConfig,
};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

#[tokio::test]
async fn rules_apply_only_to_new_inbox_mail() {
    let Some(addr) = std::env::var("RUSTLOOK_TEST_IMAP").ok() else { return };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let srv = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: "ana@example.com".into(),
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    let acc = svc
        .add_account(
            &NewAccount {
                auth: Default::default(),
                display_name: "Ana".into(),
                email: "ana@example.com".into(),
                imap: srv.clone(),
                smtp: srv,
            },
            "secreto",
        )
        .await
        .unwrap();
    // La primera sincronización no aplica reglas.
    svc.sync_account(acc.id).await.unwrap();
    let folder = |role| {
        svc.store().folders(acc.id).unwrap().into_iter().find(|f| f.role == Some(role)).unwrap()
    };
    let archive = folder(FolderRole::Archive);
    let tag = format!("R{}", std::process::id());
    let rule = |name: &str, field, contains: &str, action, target| NewRule {
        name: name.into(),
        account_id: Some(acc.id),
        field,
        contains: contains.into(),
        action,
        target_folder_id: target,
        label_id: None,
    };
    {
        let store = svc.store();
        store
            .add_rule(&rule(
                "Boletines",
                RuleField::Subject,
                &format!("boletín {tag}"),
                RuleAction::Move,
                Some(archive.id),
            ))
            .unwrap();
        store
            .add_rule(&rule("Jefa", RuleField::From, "jefa@example.com", RuleAction::Flag, None))
            .unwrap();
        let trabajo = store.labels().unwrap().into_iter().find(|l| l.name == "Trabajo").unwrap();
        store
            .add_rule(&NewRule {
                label_id: Some(trabajo.id),
                ..rule("Trabajo", RuleField::From, "jefa@example.com", RuleAction::Label, None)
            })
            .unwrap();
        store
            .add_rule(&rule(
                "Jefa leído",
                RuleField::From,
                "jefa@example.com",
                RuleAction::MarkRead,
                None,
            ))
            .unwrap();
    }

    let account = svc.store().account(acc.id).unwrap();
    let mut client = svc.imap_connect(&account).await.unwrap();
    for (from, subject) in [
        ("Tienda <news@example.com>", format!("Boletín {tag}")),
        ("Jefa <jefa@example.com>", format!("Urgente {tag}")),
        ("Otro <otro@example.com>", format!("Normal {tag}")),
    ] {
        let raw = format!("From: {from}\r\nTo: ana@example.com\r\nSubject: {subject}\r\n\r\nx\r\n");
        client.append("INBOX", None, raw.as_bytes()).await.unwrap();
    }
    let _ = client.logout().await;

    let r = svc.sync_account(acc.id).await.unwrap();
    assert_eq!(r.rules_applied, 4, "{r:?}");
    svc.sync_account(acc.id).await.unwrap();

    let find = |role, subject: &str| {
        let f = folder(role);
        svc.store().messages(f.id, 500, 0).unwrap().into_iter().find(|m| m.subject == subject)
    };
    assert!(find(FolderRole::Inbox, &format!("Boletín {tag}")).is_none());
    assert!(find(FolderRole::Archive, &format!("Boletín {tag}")).is_some());
    let urgent = find(FolderRole::Inbox, &format!("Urgente {tag}")).unwrap();
    assert!(urgent.flags.flagged && urgent.flags.seen);
    // La etiqueta sigue ahí tras volver a sincronizar (también está en el servidor).
    let labels = svc.store().message_labels(urgent.id).unwrap();
    let trabajo = svc.store().labels().unwrap().into_iter().find(|l| l.name == "Trabajo").unwrap();
    assert_eq!(labels, [trabajo.id]);
    let normal = find(FolderRole::Inbox, &format!("Normal {tag}")).unwrap();
    assert!(!normal.flags.flagged && !normal.flags.seen);

    // Limpieza: quitar las reglas para no afectar a otros tests.
    let rules = svc.store().rules().unwrap();
    for r in rules {
        svc.store().delete_rule(r.id).unwrap();
    }
}
