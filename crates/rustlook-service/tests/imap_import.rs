// SPDX-License-Identifier: GPL-3.0-or-later
//! Import a Thunderbird profile into a real IMAP account. Skipped if `RUSTLOOK_TEST_IMAP` is
//! not set.

use rustlook_core::{NewAccount, Security, ServerConfig};
use rustlook_import::SourceKind;
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn import_thunderbird_profile() {
    let Some(addr) = std::env::var("RUSTLOOK_TEST_IMAP").ok() else { return };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let srv = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: "luis@example.com".into(),
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    let account = NewAccount {
        auth: Default::default(),
        display_name: "Luis".into(),
        email: "luis@example.com".into(),
        imap: srv.clone(),
        smtp: srv,
        jmap: None,
    };
    let acc = svc.add_account(&account, "secreto").await.unwrap();
    let root = format!("Importado {}", std::process::id());
    let mut cfg = svc.settings();
    cfg.import.root_folder = root.clone();
    svc.set_settings(&cfg);

    // Thunderbird profile with Local Folders: Inbox and Archivo/Año 2023 (with "ñ").
    let tmp = tempfile::tempdir().unwrap();
    let local = tmp.path().join("Mail/Local Folders");
    std::fs::create_dir_all(local.join("Archivo.sbd")).unwrap();
    std::fs::write(
        local.join("Inbox"),
        "From - Mon Jan  2 10:00:00 2023\n\
         X-Mozilla-Status: 0005\n\
         X-Mozilla-Keys: $label1\n\
         Message-ID: <uno@ejemplo.es>\n\
         Subject: Leído y destacado\n\
         \n\
         hola\n\
         \n\
         From - Mon Jan  2 11:00:00 2023\n\
         X-Mozilla-Status: 0009\n\
         Subject: Borrado sin compactar\n\
         \n\
         x\n\
         \n\
         From - Mon Jan  2 12:00:00 2023\n\
         X-Mozilla-Status: 0000\n\
         Message-ID: <uno@ejemplo.es>\n\
         Subject: Repetido\n\
         \n\
         x\n",
    )
    .unwrap();
    std::fs::write(
        local.join("Archivo.sbd/Año 2023"),
        "From - Tue Mar 14 09:30:00 2023\nMessage-ID: <dos@ejemplo.es>\nSubject: Viejo\n\n>From escapado\n",
    )
    .unwrap();

    // Thunderbird IMAP account: the dot is not valid in Maildir++ and is replaced with "_".
    let imap = tmp.path().join("ImapMail/imap.ejemplo.es");
    std::fs::create_dir_all(&imap).unwrap();
    std::fs::write(
        imap.join("INBOX"),
        "From - Wed Mar 15 09:30:00 2023\nMessage-ID: <tres@ejemplo.es>\nSubject: Del IMAP\n\nx\n",
    )
    .unwrap();

    let plan = svc.import_plan(SourceKind::Thunderbird, tmp.path()).await.unwrap();
    let targets: Vec<&str> = plan.iter().map(|p| p.target.as_str()).collect();
    let expect = [
        format!("{root}/Local Folders/Archivo/Año 2023"),
        format!("{root}/Local Folders/Inbox"),
        format!("{root}/imap.ejemplo.es/INBOX"),
    ];
    assert_eq!(targets, expect);

    let steps = Mutex::new(Vec::new());
    let report = svc
        .import_mail(acc.id, SourceKind::Thunderbird, tmp.path(), &|p| {
            steps.lock().unwrap().push(p.folder)
        })
        .await
        .unwrap();
    assert_eq!((report.folders, report.imported, report.deleted, report.duplicates), (3, 3, 1, 1));
    assert!(report.skipped_folders.is_empty(), "{:?}", report.skipped_folders);
    assert!(steps.lock().unwrap().contains(&"Local Folders/Inbox".to_string()));

    // The sync has already downloaded them, with flags, label and date.
    let folders = svc.store().folders(acc.id).unwrap();
    let find = |name: &str| folders.iter().find(|f| f.name == name).unwrap().id;
    let inbox = svc.store().messages(find("Inbox"), 50, 0).unwrap();
    assert_eq!(inbox.len(), 1);
    assert!(inbox[0].flags.seen && inbox[0].flags.flagged);
    assert_eq!(inbox[0].labels.len(), 1);
    assert!(folders.iter().any(|f| f.path == format!("{root}/imap_ejemplo_es/INBOX")));
    let old = svc.store().messages(find("Año 2023"), 50, 0).unwrap();
    assert_eq!(old[0].subject, "Viejo");
    let body = svc.store().message_body(old[0].id).unwrap().unwrap();
    assert_eq!(body.text.as_deref().map(str::trim), Some("From escapado"));

    // Again: everything is a duplicate.
    let again =
        svc.import_mail(acc.id, SourceKind::Thunderbird, tmp.path(), &|_| {}).await.unwrap();
    assert_eq!((again.imported, again.duplicates), (0, 4));
}
