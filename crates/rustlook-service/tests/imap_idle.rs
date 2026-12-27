// SPDX-License-Identifier: GPL-3.0-or-later
//! IDLE against a real IMAP server. Skipped if `RUSTLOOK_TEST_IMAP` is not set.

use rustlook_core::{Account, NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use rustlook_service::idle::MailChange;
use std::sync::Arc;
use std::time::Duration;

/// Service with ana's account already synced. `None` without a test server.
async fn synced() -> Option<(Arc<Service>, Account)> {
    let addr = std::env::var("RUSTLOOK_TEST_IMAP").ok()?;
    let (host, port) = addr.rsplit_once(':').unwrap();
    let srv = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: "ana@example.com".into(),
    };
    let svc = Arc::new(
        Service::in_memory(Arc::new(MemorySecrets::default()))
            .unwrap()
            .with_insecure_tls_for_tests(),
    );
    let acc = svc
        .add_account(
            &NewAccount {
                auth: Default::default(),
                display_name: "Ana".into(),
                email: "ana@example.com".into(),
                imap: srv.clone(),
                smtp: srv,
                jmap: None,
            },
            "secreto",
        )
        .await
        .unwrap();
    svc.sync_account(acc.id).await.unwrap();
    Some((svc, acc))
}

/// What changes in folders other than the inbox is noticed too, and only that is synced.
#[tokio::test]
async fn other_folders_are_watched() {
    let Some((svc, acc)) = synced().await else { return };
    let mut client = svc.imap_connect(&acc).await.unwrap();
    let folder = format!("Vigilada{}", std::process::id());
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    {
        let svc = svc.clone();
        let every = Duration::from_millis(500);
        tokio::spawn(async move { svc.watch_mail_every(acc.id, tx, every).await });
    }
    let mut wait_for = async |what: Option<Vec<String>>| {
        let found = async {
            while let Some(c) = rx.recv().await {
                if c.folders == what {
                    return;
                }
            }
            panic!("the watch ended");
        };
        tokio::time::timeout(Duration::from_secs(30), found).await.expect("not noticed");
    };
    wait_for(Some(vec!["INBOX".into()])).await;

    client.create_folder(&folder).await.unwrap();
    wait_for(None).await;
    svc.sync_folders(acc.id, None).await.unwrap();

    let raw = b"From: Pepe <pepe@example.com>\r\nSubject: Filtrado\r\n\r\nHola\r\n";
    client.append(&folder, None, raw).await.unwrap();
    let only = vec![folder.clone()];
    wait_for(Some(only.clone())).await;
    let r = svc.sync_folders(acc.id, Some(&only)).await.unwrap();
    assert_eq!((r.folders, r.new_messages), (1, 1), "{r:?}");
    assert!(!svc.sync_folders(acc.id, Some(&only)).await.unwrap().changed());

    client.delete_folder(&folder).await.unwrap();
    wait_for(None).await;
    let _ = client.logout().await;
}

#[tokio::test]
async fn idle_notifies_new_mail() {
    let Some((svc, acc)) = synced().await else { return };

    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let watcher = {
        let svc = svc.clone();
        tokio::spawn(async move { svc.watch_mail(acc.id, tx).await })
    };
    // On starting it asks for the inbox, in case something arrived before.
    let inbox = MailChange { account_id: acc.id, folders: Some(vec!["INBOX".into()]) };
    let got = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await.unwrap();
    assert_eq!(got.as_ref(), Some(&inbox));
    // Let IDLE start before the mail arrives.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let account = svc.store().account(acc.id).unwrap();
    let mut client = svc.imap_connect(&account).await.unwrap();
    let raw = format!(
        "From: Pepe <pepe@example.com>\r\nTo: ana@example.com\r\nSubject: IDLE {}\r\n\r\nHola\r\n",
        std::process::id()
    );
    client.append("INBOX", None, raw.as_bytes()).await.unwrap();
    let _ = client.logout().await;

    let got = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await;
    assert!(got.unwrap() == Some(inbox), "IDLE did not report the new mail");

    drop(rx);
    tokio::time::timeout(Duration::from_secs(5), watcher)
        .await
        .expect("watch_mail did not end when the channel closed")
        .unwrap();
}
