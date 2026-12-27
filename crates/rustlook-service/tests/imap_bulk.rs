// SPDX-License-Identifier: GPL-3.0-or-later
//! Actions on many messages against a real IMAP server (see `scripts/test-imap-server.sh`).
//! Skipped if `RUSTLOOK_TEST_IMAP` is not set.

use rustlook_core::{FolderRole, MessageSummary, NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use rustlook_service::bulk::BulkAction;
use std::sync::Arc;

#[tokio::test]
async fn many_messages_from_two_accounts() {
    let Some(addr) = std::env::var("RUSTLOOK_TEST_IMAP").ok() else {
        eprintln!("RUSTLOOK_TEST_IMAP not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    let mut conf = svc.settings();
    conf.archive.granularity = rustlook_core::config::ArchiveGranularity::Single;
    conf.labels.sync_to_server = true;
    svc.set_settings(&conf);

    let tag = format!("Blk{}", std::process::id());
    let mut accounts = Vec::new();
    for user in ["ana@example.com", "luis@example.com"] {
        let srv = ServerConfig {
            host: host.into(),
            port: port.parse().unwrap(),
            security: Security::Tls,
            username: user.into(),
        };
        let new = NewAccount {
            auth: Default::default(),
            display_name: user.into(),
            email: user.into(),
            imap: srv.clone(),
            smtp: srv,
            jmap: None,
        };
        let acc = svc.add_account(&new, "secreto").await.unwrap();
        let mut c = svc.imap_connect(&acc).await.unwrap();
        c.create_folder(&tag).await.unwrap();
        for i in 0..3 {
            let raw = format!(
                "From: x@example.org\r\nSubject: {tag}\r\nMessage-ID: <{i}{tag}@{user}>\r\n\r\nhola\r\n"
            );
            c.append(&tag, None, raw.as_bytes()).await.unwrap();
        }
        svc.sync_account(acc.id).await.unwrap();
        accounts.push((acc, c));
    }
    let all = |account: Option<i64>| svc.store().search(&tag, account, 50).unwrap();
    let ids = |l: &[MessageSummary]| l.iter().map(|m| m.id).collect::<Vec<_>>();
    let folder = |account: i64, role: FolderRole| {
        svc.store().folders(account).unwrap().into_iter().find(|f| f.role == Some(role)).unwrap()
    };
    let (ana, luis) = (accounts[0].0.id, accounts[1].0.id);
    let every = ids(&all(None));
    assert_eq!(every.len(), 6);

    // Flags: both accounts, here and on the server, and only the one requested.
    let r = svc.bulk(&every, BulkAction::Star).await.unwrap();
    assert_eq!((r.done, r.failed), (6, 0), "{r:?}");
    let r = svc.bulk(&every[..2], BulkAction::Read).await.unwrap();
    assert_eq!((r.done, r.failed), (2, 0), "{r:?}");
    assert!(all(None).iter().all(|m| m.flags.flagged));
    assert_eq!(all(None).iter().filter(|m| m.flags.seen).count(), 2);
    let mut seen = 0;
    for (_, c) in &mut accounts {
        let st = c.select(&tag).await.unwrap();
        let remote = c.uids_and_flags(&st).await.unwrap();
        assert!(remote.len() == 3 && remote.iter().all(|(_, f)| f.flagged));
        seen += remote.iter().filter(|(_, f)| f.seen).count();
    }
    assert_eq!(seen, 2);

    // Labels: the others are kept, also after reading them back from the server.
    let labels = svc.store().labels().unwrap();
    let (a, b) = (labels[0].id, labels[1].id);
    svc.set_message_labels(every[0], &[b]).await.unwrap();
    let r = svc.bulk(&every, BulkAction::AddLabel { label_id: a }).await.unwrap();
    assert_eq!((r.done, r.failed), (6, 0), "{r:?}");
    for id in [ana, luis] {
        svc.sync_account(id).await.unwrap();
    }
    assert!(all(None).iter().all(|m| m.labels.contains(&a)));
    svc.bulk(&every, BulkAction::RemoveLabel { label_id: a }).await.unwrap();
    assert_eq!(svc.store().message_labels(every[0]).unwrap(), [b]);
    svc.bulk(&every, BulkAction::ClearLabels).await.unwrap();
    assert!(all(None).iter().all(|m| m.labels.is_empty()));

    // To a folder of another account: rejected without touching anything.
    let inbox = folder(ana, FolderRole::Inbox).id;
    assert!(svc.bulk(&every, BulkAction::Move { folder_id: inbox }).await.is_err());
    assert_eq!(ids(&all(None)), every);

    // Move, with one that no longer exists: the rest are moved.
    let mut mine = ids(&all(Some(ana)));
    mine.push(987_654);
    let r = svc.bulk(&mine, BulkAction::Move { folder_id: inbox }).await.unwrap();
    assert_eq!((r.done, r.failed, r.errors.len()), (3, 1, 1), "{r:?}");
    svc.sync_account(ana).await.unwrap();
    assert!(all(Some(ana)).len() == 3 && all(Some(ana)).iter().all(|m| m.folder_id == inbox));

    // Spam and back, learning.
    let r = svc.bulk(&ids(&all(Some(ana))), BulkAction::Spam).await.unwrap();
    assert_eq!((r.done, r.failed), (3, 0), "{r:?}");
    assert_eq!(svc.spam_stats().unwrap().spam, 3);
    svc.sync_account(ana).await.unwrap();
    let junk = folder(ana, FolderRole::Junk).id;
    assert!(all(Some(ana)).len() == 3 && all(Some(ana)).iter().all(|m| m.folder_id == junk));
    svc.bulk(&ids(&all(Some(ana))), BulkAction::NotSpam).await.unwrap();
    svc.sync_account(ana).await.unwrap();
    assert!(all(Some(ana)).len() == 3 && all(Some(ana)).iter().all(|m| m.folder_id == inbox));
    assert_eq!(svc.spam_stats().unwrap().spam, 0);

    // Archive those of one account and delete everything: first to the Trash, then for good.
    let r = svc.bulk(&ids(&all(Some(luis))), BulkAction::Archive).await.unwrap();
    assert_eq!((r.done, r.failed), (3, 0), "{r:?}");
    svc.sync_account(luis).await.unwrap();
    let archive = folder(luis, FolderRole::Archive).id;
    assert!(all(Some(luis)).len() == 3 && all(Some(luis)).iter().all(|m| m.folder_id == archive));
    for forever in [0, 6] {
        let now = ids(&all(None));
        assert_eq!(svc.count_deleted_forever(&now).unwrap(), forever);
        let r = svc.bulk(&now, BulkAction::Delete).await.unwrap();
        assert_eq!((r.done, r.failed), (6, 0), "{r:?}");
        for id in [ana, luis] {
            svc.sync_account(id).await.unwrap();
        }
    }
    assert!(all(None).is_empty());

    for (_, mut c) in accounts {
        c.select("INBOX").await.unwrap();
        c.delete_folder(&tag).await.unwrap();
        c.logout().await.unwrap();
    }
}
