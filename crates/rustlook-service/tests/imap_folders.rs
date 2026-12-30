// SPDX-License-Identifier: GPL-3.0-or-later
//! Managing folders against a real IMAP server (see `scripts/test-imap-server.sh`).
//! Skipped if `RUSTLOOK_TEST_IMAP` is not set.

use rustlook_core::{
    FolderRole, NewAccount, NewRule, RuleAction, RuleField, Security, ServerConfig,
};
use rustlook_secrets::MemorySecrets;
use rustlook_service::folders::readable_path;
use rustlook_service::{Error, Service};
use std::sync::Arc;

#[tokio::test]
async fn create_rename_delete_and_empty() {
    let Some(addr) = std::env::var("RUSTLOOK_TEST_IMAP").ok() else {
        eprintln!("RUSTLOOK_TEST_IMAP not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    // A mailbox of its own: emptying the Trash would affect the other tests.
    let srv = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: "marta@example.com".into(),
    };
    let new = NewAccount {
        auth: Default::default(),
        display_name: "Marta".into(),
        email: "marta@example.com".into(),
        imap: srv.clone(),
        smtp: srv,
        jmap: None,
    };
    let acc = svc.add_account(&new, "secreto").await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    let folder = |path: &str| {
        let all = svc.store().folders(acc.id).unwrap();
        all.into_iter().find(|f| readable_path(f) == path)
    };
    let role = |r: FolderRole| {
        let all = svc.store().folders(acc.id).unwrap();
        all.into_iter().find(|f| f.role == Some(r)).unwrap()
    };
    let trash = role(FolderRole::Trash);
    svc.empty_folder(trash.id).await.unwrap();

    // Create, with accents and inside another one.
    let tag = format!("Año & más {}", std::process::id());
    let top = svc.create_folder(acc.id, None, &format!(" {tag} ")).await.unwrap();
    assert_eq!((top.name.as_str(), readable_path(&top)), (tag.as_str(), tag.clone()));
    let child = svc.create_folder(acc.id, Some(top.id), "Facturas").await.unwrap();
    assert_eq!(readable_path(&child), format!("{tag}/Facturas"));
    let repeated = svc.create_folder(acc.id, None, &tag).await;
    assert!(matches!(repeated, Err(Error::Store(rustlook_store::Error::Conflict(_)))));
    assert!(svc.create_folder(acc.id, None, "a/b").await.is_err());

    // Rename: ids, messages and rules stay.
    let mut c = svc.imap_connect(&acc).await.unwrap();
    for (path, n) in [(&top.path, 2), (&child.path, 1)] {
        for i in 0..n {
            let raw = format!("From: x@example.org\r\nSubject: {i}\r\n\r\nhola\r\n");
            c.append(path, None, raw.as_bytes()).await.unwrap();
        }
    }
    svc.sync_account(acc.id).await.unwrap();
    let rule = NewRule {
        name: "Facturas".into(),
        account_id: Some(acc.id),
        field: RuleField::Subject,
        contains: "factura".into(),
        action: RuleAction::Move,
        target_folder_id: Some(child.id),
        label_id: None,
    };
    svc.store().add_rule(&rule).unwrap();
    let renamed = svc.rename_folder(top.id, &format!("{tag} bis")).await.unwrap();
    assert_eq!((renamed.id, renamed.name.as_str()), (top.id, format!("{tag} bis").as_str()));
    svc.sync_account(acc.id).await.unwrap();
    assert!(folder(&tag).is_none());
    let moved = folder(&format!("{tag} bis/Facturas")).unwrap();
    assert_eq!((moved.id, moved.total_count), (child.id, 1));
    assert_eq!(svc.store().rules().unwrap().len(), 1);
    svc.rename_folder(child.id, "Recibos").await.unwrap();
    assert!(folder(&format!("{tag} bis/Recibos")).is_some());

    // The special ones are left alone, and only the Trash and Junk are emptied.
    let inbox = role(FolderRole::Inbox);
    assert!(matches!(svc.rename_folder(inbox.id, "x").await, Err(Error::Invalid(_))));
    assert!(matches!(svc.delete_folder(trash.id).await, Err(Error::Invalid(_))));
    assert!(matches!(svc.empty_folder(inbox.id).await, Err(Error::Invalid(_))));

    // Delete: the messages go to the Trash, also those not downloaded yet.
    let raw = b"From: x@example.org\r\nSubject: nuevo\r\n\r\nhola\r\n";
    c.append(&renamed.path, None, raw).await.unwrap();
    let d = svc.folder_deletion(top.id).await.unwrap();
    assert_eq!((d.messages, d.subfolders, d.rules, d.forever), (3, 1, 1, false));
    svc.delete_folder(top.id).await.unwrap();
    assert!(svc.store().folder(child.id).is_err() && svc.store().rules().unwrap().is_empty());
    svc.sync_account(acc.id).await.unwrap();
    assert!(folder(&format!("{tag} bis")).is_none());
    assert_eq!(role(FolderRole::Trash).total_count, 4);

    // Inside the Trash, for good; and emptying it takes its subfolders too.
    for name in ["Vieja", "Otra"] {
        let f = svc.create_folder(acc.id, Some(trash.id), name).await.unwrap();
        c.append(&f.path, None, raw).await.unwrap();
    }
    let old = folder("Trash/Vieja").unwrap();
    assert!(svc.folder_deletion(old.id).await.unwrap().forever);
    svc.delete_folder(old.id).await.unwrap();
    assert_eq!(svc.empty_folder(trash.id).await.unwrap(), 4);
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(role(FolderRole::Trash).total_count, 0);
    assert!(folder("Trash/Otra").is_none());

    // Junk is emptied the same way, without going through the Trash.
    let junk = role(FolderRole::Junk);
    svc.empty_folder(junk.id).await.unwrap();
    for _ in 0..3 {
        c.append(&junk.path, None, raw).await.unwrap();
    }
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(role(FolderRole::Junk).total_count, 3);
    assert_eq!(svc.empty_folder(junk.id).await.unwrap(), 3);
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(role(FolderRole::Junk).total_count, 0);
    assert_eq!(role(FolderRole::Trash).total_count, 0);
}
