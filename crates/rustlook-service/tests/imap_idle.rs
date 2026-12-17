// SPDX-License-Identifier: GPL-3.0-or-later
//! IDLE contra un IMAP real. Se salta si no se define `RUSTLOOK_TEST_IMAP`.

use rustlook_core::{NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn idle_notifies_new_mail() {
    let Some(addr) = std::env::var("RUSTLOOK_TEST_IMAP").ok() else { return };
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
            },
            "secreto",
        )
        .await
        .unwrap();
    svc.sync_account(acc.id).await.unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let watcher = {
        let svc = svc.clone();
        tokio::spawn(async move { svc.watch_inbox(acc.id, tx).await })
    };
    // Deja que IDLE arranque antes de que llegue el correo.
    tokio::time::sleep(Duration::from_secs(2)).await;

    let account = svc.store().account(acc.id).unwrap();
    let mut client = svc.imap_connect(&account).await.unwrap();
    let raw = format!(
        "From: Pepe <pepe@example.com>\r\nTo: ana@example.com\r\nSubject: IDLE {}\r\n\r\nHola\r\n",
        std::process::id()
    );
    client.append("INBOX", None, raw.as_bytes()).await.unwrap();
    let _ = client.logout().await;

    let got = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await;
    assert!(matches!(got, Ok(Some(()))), "IDLE no avisó del correo nuevo");

    drop(rx);
    tokio::time::timeout(Duration::from_secs(5), watcher)
        .await
        .expect("watch_inbox no terminó al cerrar el canal")
        .unwrap();
}
