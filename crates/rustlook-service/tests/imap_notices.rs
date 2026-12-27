// SPDX-License-Identifier: GPL-3.0-or-later
//! Which new mail is notified, against a real IMAP server. Skipped if `RUSTLOOK_TEST_IMAP` is
//! not set.

use rustlook_core::{
    FolderRole, NewAccount, NewNotificationRule, NewRule, NotificationAction, Priority, RuleAction,
    RuleField, Security, ServerConfig,
};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

#[tokio::test]
async fn notices_of_new_mail() {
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
    let new = NewAccount {
        auth: Default::default(),
        display_name: "Ana".into(),
        email: "ana@example.com".into(),
        imap: srv.clone(),
        smtp: srv,
        jmap: None,
    };
    let acc = svc.add_account(&new, "secreto").await.unwrap();
    let tag = format!("N{}", std::process::id());
    let mut client = svc.imap_connect(&acc).await.unwrap();
    let mail = |name: &str, header: &str| {
        format!(
            "From: Jefa <jefa@example.com>\r\nTo: ana@example.com\r\nMessage-ID: <{name}.{tag}@x>\
             \r\nSubject: {name} {tag}\r\n{header}\r\nx\r\n"
        )
    };
    client.append("INBOX", None, mail("antiguo", "").as_bytes()).await.unwrap();

    // What was already there is not notified.
    assert!(svc.sync_account(acc.id).await.unwrap().notices.is_empty());

    let folder = |role| {
        svc.store().folders(acc.id).unwrap().into_iter().find(|f| f.role == Some(role)).unwrap()
    };
    let archive = folder(FolderRole::Archive);
    let mail_rule = NewRule {
        name: "Boletines".into(),
        account_id: Some(acc.id),
        field: RuleField::Subject,
        contains: format!("boletín {tag}"),
        action: RuleAction::Move,
        target_folder_id: Some(archive.id),
        label_id: None,
    };
    svc.store().add_rule(&mail_rule).unwrap();
    let urgent = NewNotificationRule {
        action: NotificationAction::Urgent,
        account_id: Some(acc.id),
        sender: "jefa".into(),
        priority: Some(Priority::High),
        ..Default::default()
    };
    svc.store().add_notification_rule(&urgent).unwrap();
    let archived = NewNotificationRule { folder_id: Some(archive.id), ..Default::default() };
    svc.store().add_notification_rule(&archived).unwrap();

    for (name, header) in [("urgente", "X-Priority: 1\r\n"), ("normal", ""), ("boletín", "")] {
        client.append("INBOX", None, mail(name, header).as_bytes()).await.unwrap();
    }
    let _ = client.logout().await;

    let mut seen = Vec::new();
    // The moved one is notified when it reaches its folder: in this sync or in the next one.
    for _ in 0..3 {
        for n in svc.sync_account(acc.id).await.unwrap().notices {
            if let Some(name) = n.subject.strip_suffix(&format!(" {tag}")) {
                seen.push((name.to_string(), n.urgent));
            }
        }
    }
    seen.sort();
    let expected = [("boletín", false), ("normal", false), ("urgente", true)];
    assert_eq!(seen, expected.map(|(name, urgent)| (name.to_string(), urgent)));
}
