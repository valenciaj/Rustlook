// SPDX-License-Identifier: GPL-3.0-or-later
//! Test against a real IMAP server. Skipped if `RUSTLOOK_TEST_IMAP` is not set (e.g.
//! `127.0.0.1:1993`). See `scripts/test-imap-server.sh`.

use rustlook_core::{Credential, Flags, NewAccount, Security, ServerConfig};
use rustlook_mail::imap::ImapClient;
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

const USER: &str = "ana@example.com";
const PASS: &str = "secreto";

fn server() -> Option<ServerConfig> {
    let addr = std::env::var("RUSTLOOK_TEST_IMAP").ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    Some(ServerConfig {
        host: host.into(),
        port: port.parse().ok()?,
        security: Security::Tls,
        username: USER.into(),
    })
}

async fn connect(s: &ServerConfig) -> ImapClient {
    let tls = native_tls::TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .danger_accept_invalid_hostnames(true)
        .build()
        .unwrap();
    ImapClient::connect_with(s, &Credential::Password(PASS.into()), tls).await.unwrap()
}

fn mail(n: u32, subject: &str) -> Vec<u8> {
    format!(
        "From: Remitente <r@example.org>\r\nTo: {USER}\r\nSubject: {subject}\r\n\
         Message-ID: <m{n}@example.org>\r\nDate: Wed, 16 Dec 2026 1{n}:00:00 +0000\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nCuerpo número {n}.\r\n"
    )
    .into_bytes()
}

#[tokio::test]
async fn sync_against_real_server() {
    let Some(srv) = server() else {
        eprintln!("RUSTLOOK_TEST_IMAP not set: test skipped");
        return;
    };
    let folder = format!("Prueba{}", std::process::id());

    // Set up: new folder with 3 messages, one already read.
    let mut c = connect(&srv).await;
    c.create_folder(&folder).await.unwrap();
    c.append(&folder, None, &mail(1, "Primero")).await.unwrap();
    c.append(&folder, Some("(\\Seen)"), &mail(2, "Segundo")).await.unwrap();
    c.append(&folder, None, &mail(3, "Tercero")).await.unwrap();

    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let acc = svc
        .add_account(
            &NewAccount {
                auth: Default::default(),
                display_name: "Ana".into(),
                email: USER.into(),
                imap: srv.clone(),
                smtp: srv.clone(),
                jmap: None,
            },
            PASS,
        )
        .await
        .unwrap();

    // 1st sync: downloads everything.
    let r = svc.sync_with(acc.id, connect(&srv).await).await.unwrap();
    assert!(r.new_messages >= 3, "{r:?}");
    let f = svc.store().folders(acc.id).unwrap().into_iter().find(|f| f.path == folder).unwrap();
    assert_eq!((f.total_count, f.unread_count), (3, 2));
    let inbox = svc.store().folders(acc.id).unwrap().remove(0);
    assert_eq!(inbox.role, Some(rustlook_core::FolderRole::Inbox));
    let msgs = svc.store().messages(f.id, 10, 0).unwrap();
    assert_eq!(msgs[0].subject, "Tercero");
    assert!(svc.store().search("número", Some(acc.id), 10).unwrap().len() >= 3);

    // 2nd sync without changes: nothing new.
    let r = svc.sync_with(acc.id, connect(&srv).await).await.unwrap();
    assert_eq!((r.new_messages, r.updated_flags, r.deleted), (0, 0, 0));

    // Changes on the server: read 1, delete 3, a 4th arrives.
    let st = c.select(&folder).await.unwrap();
    let uids: Vec<u32> = c.uids_and_flags(&st).await.unwrap().into_iter().map(|x| x.0).collect();
    c.store_flags(uids[0], Flags { seen: true, ..Default::default() }).await.unwrap();
    c.delete_messages(&[uids[2]]).await.unwrap();
    c.append(&folder, None, &mail(4, "Cuarto")).await.unwrap();

    let r = svc.sync_with(acc.id, connect(&srv).await).await.unwrap();
    assert_eq!((r.new_messages, r.updated_flags, r.deleted), (1, 1, 1), "{r:?}");
    let f = svc.store().folder(f.id).unwrap();
    assert_eq!((f.total_count, f.unread_count), (3, 1));

    // Only the flags change, and then only one is deleted.
    c.store_flags(uids[0], Flags { flagged: true, ..Default::default() }).await.unwrap();
    let r = svc.sync_with(acc.id, connect(&srv).await).await.unwrap();
    assert_eq!((r.new_messages, r.updated_flags, r.deleted), (0, 1, 0), "{r:?}");
    c.delete_messages(&[uids[1]]).await.unwrap();
    let r = svc.sync_with(acc.id, connect(&srv).await).await.unwrap();
    assert_eq!((r.new_messages, r.updated_flags, r.deleted), (0, 0, 1), "{r:?}");
    assert!(svc.store().folder_sync_state(f.id).unwrap().modseq.is_some());

    // One arrives and another is deleted: the same number of messages as before.
    c.append(&folder, None, &mail(6, "Sexto")).await.unwrap();
    c.delete_messages(&[uids[0]]).await.unwrap();
    let r = svc.sync_with(acc.id, connect(&srv).await).await.unwrap();
    assert_eq!((r.new_messages, r.deleted), (1, 1), "{r:?}");

    // A change here that did not reach the server: the server's flags come back.
    let id = svc.store().local_uids(f.id).unwrap()[0].0;
    svc.store().set_flags(id, Flags { answered: true, ..Default::default() }).unwrap();
    let r = svc.sync_with(acc.id, connect(&srv).await).await.unwrap();
    assert_eq!(r.updated_flags, 1, "{r:?}");
    assert!(!svc.store().message(id).unwrap().flags.answered);

    // New UIDVALIDITY (folder recreated): the local copy is rebuilt.
    c.select("INBOX").await.unwrap();
    c.delete_folder(&folder).await.unwrap();
    c.create_folder(&folder).await.unwrap();
    c.append(&folder, None, &mail(5, "Quinto")).await.unwrap();
    svc.sync_with(acc.id, connect(&srv).await).await.unwrap();
    let f = svc.store().folders(acc.id).unwrap().into_iter().find(|f| f.path == folder).unwrap();
    assert_eq!(f.total_count, 1);
    assert_eq!(svc.store().messages(f.id, 10, 0).unwrap()[0].subject, "Quinto");

    // Folder deleted on the server: disappears locally.
    c.delete_folder(&folder).await.unwrap();
    svc.sync_with(acc.id, connect(&srv).await).await.unwrap();
    assert!(!svc.store().folders(acc.id).unwrap().iter().any(|f| f.path == folder));
    c.logout().await.unwrap();

    // Wrong password.
    let tls =
        native_tls::TlsConnector::builder().danger_accept_invalid_certs(true).build().unwrap();
    let err = ImapClient::connect_with(&srv, &Credential::Password("mala".into()), tls)
        .await
        .err()
        .unwrap();
    assert!(matches!(err, rustlook_mail::Error::Auth), "{err}");
}

#[tokio::test]
async fn starttls_login() {
    let Some(addr) = std::env::var("RUSTLOOK_TEST_IMAP_STARTTLS").ok() else { return };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let srv = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Starttls,
        username: USER.into(),
    };
    let mut c = connect(&srv).await;
    assert!(c.list_folders().await.unwrap().iter().any(|f| f.path == "INBOX"));
    c.logout().await.unwrap();
}
