// SPDX-License-Identifier: GPL-3.0-or-later
//! Actions against a real IMAP server (see `scripts/test-imap-server.sh`). Skipped if
//! `RUSTLOOK_TEST_IMAP` is not set.

use rustlook_core::{Flags, FolderRole, NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

const USER: &str = "ana@example.com";

#[tokio::test]
async fn move_delete_archive_and_flags() {
    let Some(addr) = std::env::var("RUSTLOOK_TEST_IMAP").ok() else {
        eprintln!("RUSTLOOK_TEST_IMAP not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let srv = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: USER.into(),
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    // Archive without subfolders (imap_archive.rs tests those).
    let mut conf = svc.settings();
    conf.archive.granularity = rustlook_core::config::ArchiveGranularity::Single;
    svc.set_settings(&conf);
    let acc = svc
        .add_account(
            &NewAccount {
                auth: Default::default(),
                display_name: "Ana".into(),
                email: USER.into(),
                imap: srv.clone(),
                smtp: srv,
                jmap: None,
            },
            "secreto",
        )
        .await
        .unwrap();

    let tag = format!("Acc{}", std::process::id());
    let (src, dst) = (format!("{tag}a"), format!("{tag}b"));
    let mut c = svc.imap_connect(&acc).await.unwrap();
    c.create_folder(&src).await.unwrap();
    c.create_folder(&dst).await.unwrap();
    for (i, subj) in ["Mover", "Borrar", "Archivar"].iter().enumerate() {
        let raw = format!(
            "From: x@example.org\r\nSubject: {subj} {tag}\r\nMessage-ID: <{i}{tag}@x>\r\n\r\nhola\r\n"
        );
        c.append(&src, None, raw.as_bytes()).await.unwrap();
    }
    svc.sync_account(acc.id).await.unwrap();

    let find = |svc: &Service, subj: &str| {
        svc.store().search(&format!("{subj} {tag}"), Some(acc.id), 10).unwrap().into_iter().next()
    };
    let folder = |svc: &Service, path: &str| {
        svc.store().folders(acc.id).unwrap().into_iter().find(|f| f.path == path).unwrap()
    };
    let role = |svc: &Service, r: FolderRole| {
        svc.store().folders(acc.id).unwrap().into_iter().find(|f| f.role == Some(r)).unwrap()
    };

    // Flags: unread -> read + starred, and it reaches the server.
    let m = find(&svc, "Mover").unwrap();
    svc.set_message_flags(m.id, Flags { seen: true, flagged: true, ..m.flags }).await.unwrap();
    let st = c.select(&src).await.unwrap();
    let remote = c.uids_and_flags(&st).await.unwrap();
    assert!(remote.iter().any(|(_, f)| f.seen && f.flagged));

    // Without a connection the change stays here and is sent on the next sync, without undoing
    // what was changed on the server in the meantime.
    let m = find(&svc, "Mover").unwrap();
    let offline = |port: u16| {
        let imap = ServerConfig { port, ..acc.imap.clone() };
        NewAccount {
            auth: Default::default(),
            display_name: "Ana".into(),
            email: USER.into(),
            smtp: imap.clone(),
            imap,
            jmap: None,
        }
    };
    svc.store().update_account(acc.id, &offline(1)).unwrap();
    svc.set_message_flags(m.id, Flags { flagged: false, ..m.flags }).await.unwrap();
    svc.store().update_account(acc.id, &offline(acc.imap.port)).unwrap();
    c.select(&src).await.unwrap();
    c.store_flags(m.uid, Flags { seen: false, ..m.flags }).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    let both = Flags { seen: false, flagged: false, ..m.flags };
    assert_eq!(svc.store().message(m.id).unwrap().flags, both);
    let st = c.select(&src).await.unwrap();
    let remote = c.uids_and_flags(&st).await.unwrap();
    assert!(remote.contains(&(m.uid, both)), "{remote:?}");

    // Move.
    svc.move_message(m.id, folder(&svc, &dst).id).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(find(&svc, "Mover").unwrap().folder_id, folder(&svc, &dst).id);

    // Delete: to the Trash; delete again: permanent.
    let m = find(&svc, "Borrar").unwrap();
    svc.delete_message(m.id).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    let m = find(&svc, "Borrar").unwrap();
    assert_eq!(m.folder_id, role(&svc, FolderRole::Trash).id);
    svc.delete_message(m.id).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert!(find(&svc, "Borrar").is_none());

    // Archive.
    let m = find(&svc, "Archivar").unwrap();
    svc.archive_message(m.id).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(find(&svc, "Archivar").unwrap().folder_id, role(&svc, FolderRole::Archive).id);

    // Clean-up: empty this test's Archive and delete folders.
    let m = find(&svc, "Archivar").unwrap();
    svc.delete_message(m.id).await.unwrap(); // to the trash
    c.select("INBOX").await.unwrap();
    c.delete_folder(&src).await.unwrap();
    c.delete_folder(&dst).await.unwrap();
    c.logout().await.unwrap();
}
