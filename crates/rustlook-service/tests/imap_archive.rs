// SPDX-License-Identifier: GPL-3.0-or-later
//! Archiving by date against a real IMAP server (see `scripts/test-imap-server.sh`). Skipped
//! if `RUSTLOOK_TEST_IMAP` is not set.

use rustlook_core::config::ArchiveGranularity;
use rustlook_core::{FolderRole, NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

const USER: &str = "luis@example.com";

#[tokio::test]
async fn archive_by_date_and_auto() {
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
    let acc = svc
        .add_account(
            &NewAccount {
                auth: Default::default(),
                display_name: "Luis".into(),
                email: USER.into(),
                imap: srv.clone(),
                smtp: srv,
                jmap: None,
            },
            "secreto",
        )
        .await
        .unwrap();

    let tag = format!("Arc{}", std::process::id());
    let mut c = svc.imap_connect(&acc).await.unwrap();
    // (subject, date, flags on upload)
    let mails = [
        ("Viejo leido", "Sat, 15 Mar 2025 12:00:00 +0000", Some("(\\Seen)")),
        ("Viejo sin leer", "Sun, 16 Mar 2025 12:00:00 +0000", None),
        ("Viejo destacado", "Mon, 17 Mar 2025 12:00:00 +0000", Some("(\\Seen \\Flagged)")),
        ("Boton", "Wed, 10 Jul 2024 12:00:00 +0000", None),
    ];
    for (i, (subj, date, flags)) in mails.iter().enumerate() {
        let raw = format!(
            "From: x@example.org\r\nDate: {date}\r\nSubject: {subj} {tag}\r\nMessage-ID: <{i}{tag}@x>\r\n\r\nhola\r\n"
        );
        c.append("INBOX", *flags, raw.as_bytes()).await.unwrap();
    }
    svc.sync_account(acc.id).await.unwrap();
    let find = |subj: &str| {
        svc.store().search(&format!("{subj} {tag}"), Some(acc.id), 10).unwrap().into_iter().next()
    };
    let path_of = |folder_id: i64| svc.store().folder(folder_id).unwrap().path;
    let archive = svc
        .store()
        .folders(acc.id)
        .unwrap()
        .into_iter()
        .find(|f| f.role == Some(FolderRole::Archive))
        .unwrap()
        .path;

    // Archive button, by year: creates Archive/2024.
    let m = find("Boton").unwrap();
    svc.archive_message(m.id).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(path_of(find("Boton").unwrap().folder_id), format!("{archive}/2024"));

    // Automatic by month: only read, unstarred mail more than 30 days old.
    let mut conf = svc.settings();
    conf.archive.granularity = ArchiveGranularity::Monthly;
    conf.archive.auto = true;
    conf.archive.older_than_days = 30;
    svc.set_settings(&conf);
    let pending = svc.auto_archive_candidates(acc.id).unwrap();
    assert!(pending.iter().any(|p| p.id == find("Viejo leido").unwrap().id));
    let report = svc.sync_account(acc.id).await.unwrap();
    assert!(report.archived >= 1, "{report:?}");
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(path_of(find("Viejo leido").unwrap().folder_id), format!("{archive}/2025/2025-03"));
    let inbox = |subj: &str| {
        let id = find(subj).unwrap().folder_id;
        svc.store().folder(id).unwrap().role == Some(FolderRole::Inbox)
    };
    assert!(inbox("Viejo sin leer") && inbox("Viejo destacado"));
    // What is already in the archive is not moved again.
    let button = find("Boton").unwrap().id;
    assert!(svc.auto_archive_candidates(acc.id).unwrap().iter().all(|p| p.id != button));

    // Clean-up: delete this test's messages and the subfolders created.
    conf.archive.auto = false;
    svc.set_settings(&conf);
    for (subj, ..) in mails {
        if let Some(m) = find(subj) {
            let _ = svc.delete_message(m.id).await;
        }
    }
    c.select("INBOX").await.unwrap();
    for p in ["2025/2025-03", "2025", "2024"] {
        let _ = c.delete_folder(&format!("{archive}/{p}")).await;
    }
    c.logout().await.unwrap();
}
