// SPDX-License-Identifier: GPL-3.0-or-later
//! Attachments and shared files against the MinIO from `scripts/test-s3-server.sh`. Skipped
//! without `RUSTLOOK_TEST_S3`; the part that needs mail, also without `RUSTLOOK_TEST_IMAP`.

use rustlook_core::config::{Config, StorageConfig};
use rustlook_core::{
    AttachmentData, FolderRole, NewAccount, NewMessage, OutgoingMessage, Security, ServerConfig,
};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use rustlook_service::storage_move::MoveReport;
use std::sync::{Arc, Mutex};

const SECRET: &str = "secreto123";

async fn service(endpoint: &str, prefix: &str) -> Service {
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    svc.set_settings(&Config { storage: storage(endpoint, prefix), ..Default::default() });
    svc.set_storage_secret(SECRET).await.unwrap();
    svc
}

fn storage(endpoint: &str, prefix: &str) -> StorageConfig {
    StorageConfig {
        enabled: true,
        endpoint: endpoint.into(),
        bucket: "correo".into(),
        access_key: "rustlook".into(),
        prefix: format!("{prefix}{}", std::process::id()),
        store_attachments: true,
        min_attachment_kb: 1,
        ..Default::default()
    }
}

fn change(svc: &Service, f: impl FnOnce(&mut StorageConfig)) {
    let mut c = svc.settings();
    f(&mut c.storage);
    svc.set_settings(&c);
}

fn account(imap: Option<&str>) -> NewAccount {
    let (host, port) = imap.and_then(|a| a.rsplit_once(':')).unwrap_or(("127.0.0.1", "1"));
    let server = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: "luis@example.com".into(),
    };
    NewAccount {
        auth: Default::default(),
        display_name: "Luis".into(),
        email: "luis@example.com".into(),
        imap: server.clone(),
        smtp: server,
        jmap: None,
    }
}

fn file(name: &str, data: Vec<u8>) -> AttachmentData {
    AttachmentData {
        filename: Some(name.into()),
        content_type: "application/pdf".into(),
        content_id: None,
        data,
    }
}

fn message(uid: u32, attachments: Vec<AttachmentData>) -> NewMessage {
    NewMessage {
        uid,
        message_id: Some(format!("<{uid}@example.com>")),
        in_reply_to: None,
        references: vec![],
        subject: "Con adjuntos".into(),
        from: None,
        to: vec![],
        cc: vec![],
        date: chrono::Utc::now(),
        flags: Default::default(),
        size: 10,
        body_text: Some("Hola".into()),
        body_html: None,
        raw: Some(b"Subject: Con adjuntos\r\n\r\nHola\r\n".to_vec()),
        attachments,
        keywords: vec![],
    }
}

#[tokio::test]
async fn connection_errors_are_told_apart() {
    let Ok(url) = std::env::var("RUSTLOOK_TEST_S3") else {
        eprintln!("RUSTLOOK_TEST_S3 not set: test skipped");
        return;
    };
    use rustlook_s3::Error as S3;
    use rustlook_service::Error::Storage;
    let svc = service(&url, "check").await;
    let good = storage(&url, "check");
    svc.test_storage(&good, None).await.unwrap();
    svc.test_storage(&good, Some(SECRET)).await.unwrap();
    let r = svc.test_storage(&good, Some("otra")).await;
    assert!(matches!(r, Err(Storage(S3::Auth))), "{r:?}");
    let r = svc.test_storage(&StorageConfig { bucket: "nada".into(), ..good.clone() }, None).await;
    assert!(matches!(r, Err(Storage(S3::NoBucket))), "{r:?}");
    let r = svc.test_storage(&StorageConfig { bucket: String::new(), ..good }, None).await;
    assert!(matches!(r, Err(rustlook_service::Error::Action(_))), "{r:?}");
}

#[tokio::test]
async fn attachments_live_in_the_bucket() {
    let Ok(url) = std::env::var("RUSTLOOK_TEST_S3") else {
        eprintln!("RUSTLOOK_TEST_S3 not set: test skipped");
        return;
    };
    let svc = service(&url, "att").await;
    let acc = svc.add_account(&account(None), "x").await.unwrap();
    let (inbox, drafts) = {
        let s = svc.store();
        (
            s.upsert_folder(acc.id, "INBOX", "Entrada", Some(FolderRole::Inbox)).unwrap(),
            s.upsert_folder(acc.id, "Drafts", "Borradores", Some(FolderRole::Drafts)).unwrap(),
        )
    };
    let big = vec![7u8; 5000];
    let logo = AttachmentData { content_id: Some("logo".into()), ..file("l.png", vec![1; 5000]) };
    let (first, second, draft) = {
        let mut s = svc.store();
        let parts = vec![file("ñ.pdf", big.clone()), file("corto.pdf", vec![1; 10]), logo];
        (
            s.upsert_message(inbox, &message(1, parts)).unwrap(),
            s.upsert_message(inbox, &message(2, vec![file("copia.pdf", big.clone())])).unwrap(),
            s.upsert_message(drafts, &message(1, vec![file("b.pdf", vec![3; 5000])])).unwrap(),
        )
    };
    let remote = |id: i64| -> Vec<bool> {
        svc.store().attachments(id).unwrap().iter().map(|a| a.remote).collect()
    };

    // With a local copy nothing changes here.
    assert_eq!(svc.sync_storage().await.unwrap().uploaded, 2);
    assert_eq!(remote(first), [false, false, false]);
    assert_eq!(svc.sync_storage().await.unwrap().uploaded, 0);
    assert!(svc.store().message_raw(first).unwrap().is_some());

    // Without it, only large attachments leave, and they are downloaded on demand.
    change(&svc, |c| c.keep_local = false);
    svc.sync_storage().await.unwrap();
    assert_eq!(remote(first), [true, false, false]);
    assert_eq!(remote(draft), [false]);
    assert!(svc.store().message_raw(first).unwrap().is_none());
    let id = svc.store().attachments(first).unwrap()[0].id;
    assert!(svc.store().attachment_data(id).unwrap().1.is_none());
    assert_eq!(svc.attachment_content(id).await.unwrap().1, big);
    // Disabling the storage does not lose them.
    change(&svc, |c| c.enabled = false);
    assert_eq!(svc.attachment_content(id).await.unwrap().1, big);
    assert!(svc.sync_storage().await.is_err());
    change(&svc, |c| c.enabled = true);

    // The object is shared by both messages: it is deleted with the last one.
    svc.store().delete_message(second).unwrap();
    assert_eq!(svc.sync_storage().await.unwrap().deleted, 0);
    assert_eq!(svc.attachment_content(id).await.unwrap().1, big);
    svc.store().delete_message(first).unwrap();
    assert_eq!(svc.sync_storage().await.unwrap().deleted, 1);
}

/// What is in the bucket under a key, as whoever runs the storage sees it.
async fn stored(svc: &Service, key: &str) -> Option<Vec<u8>> {
    let c = svc.settings().storage;
    let client = rustlook_s3::Client::new(rustlook_s3::Options {
        endpoint: c.endpoint,
        bucket: c.bucket,
        path_style: true,
        access_key: c.access_key,
        secret_key: SECRET.into(),
        ..Default::default()
    })
    .unwrap();
    client.get(key, 0).await.ok()
}

#[tokio::test]
async fn attachments_are_encrypted_in_the_bucket() {
    let Ok(url) = std::env::var("RUSTLOOK_TEST_S3") else {
        eprintln!("RUSTLOOK_TEST_S3 not set: test skipped");
        return;
    };
    let svc = service(&url, "enc").await;
    // As uploaded by a version that did not encrypt.
    change(&svc, |c| c.encrypt_attachments = false);
    let (ids, files) = with_uploaded(&svc).await;
    let key = |id: i64| svc.store().attachment_remote_key(id).unwrap().unwrap();
    let old = [key(ids[0]), key(ids[1])];
    assert_eq!(stored(&svc, &old[0]).await.as_ref(), Some(&files[0]));

    // One of them is not what was uploaded: it is neither replaced nor deleted.
    let bucket = svc.settings().storage;
    let client = rustlook_s3::Client::new(rustlook_s3::Options {
        endpoint: bucket.endpoint,
        bucket: bucket.bucket,
        path_style: true,
        access_key: bucket.access_key,
        secret_key: SECRET.into(),
        ..Default::default()
    })
    .unwrap();
    let meta = rustlook_s3::Meta { content_type: "", download_as: None };
    client.put(&old[1], b"otro".to_vec(), &meta).await.unwrap();

    change(&svc, |c| c.encrypt_attachments = true);
    let r = svc.sync_storage().await.unwrap();
    assert_eq!((r.uploaded, r.encrypted, r.deleted), (0, 1, 1));
    assert_eq!(key(ids[1]), old[1]);
    assert_eq!(stored(&svc, &old[1]).await.unwrap(), b"otro");
    assert_eq!(stored(&svc, &old[0]).await, None);
    let new = key(ids[0]);
    let hash = old[0].rsplit('/').next().unwrap();
    assert!(new.ends_with(".enc") && !new.contains(hash), "{new}");
    let sealed = stored(&svc, &new).await.unwrap();
    assert_eq!(sealed.len(), files[0].len() + 32);
    assert!(!sealed.windows(16).any(|w| w == &files[0][..16]));
    assert_eq!(svc.attachment_content(ids[0]).await.unwrap().1, files[0]);

    // Put back and changed without encryption: what is encrypted still opens.
    client.put(&old[1], files[1].clone(), &meta).await.unwrap();
    assert_eq!(svc.sync_storage().await.unwrap().encrypted, 1);
    assert_eq!(svc.sync_storage().await.unwrap(), Default::default());
    change(&svc, |c| c.encrypt_attachments = false);
    assert_eq!(svc.attachment_content(ids[1]).await.unwrap().1, files[1]);

    // An object altered in the bucket is not taken for good.
    client.put(&new, sealed[..sealed.len() - 1].to_vec(), &meta).await.unwrap();
    assert!(svc.attachment_content(ids[0]).await.is_err());
    assert_eq!(svc.restore_attachments(&|_, _| ()).await.unwrap(), report(1, 1));
}

/// Two messages with one attachment each, uploaded and without a local copy.
async fn with_uploaded(svc: &Service) -> (Vec<i64>, Vec<Vec<u8>>) {
    let acc = svc.add_account(&account(None), "x").await.unwrap();
    let inbox =
        svc.store().upsert_folder(acc.id, "INBOX", "Entrada", Some(FolderRole::Inbox)).unwrap();
    let files = vec![vec![7u8; 5000], (0..300_000u32).map(|i| (i * 7) as u8).collect()];
    let mut ids = vec![];
    for (i, data) in files.iter().enumerate() {
        let mut s = svc.store();
        let m = message(i as u32 + 1, vec![file("ñ.pdf", data.clone())]);
        let id = s.upsert_message(inbox, &m).unwrap();
        ids.push(s.attachments(id).unwrap()[0].id);
    }
    change(svc, |c| c.keep_local = false);
    assert_eq!(svc.sync_storage().await.unwrap().uploaded, 2);
    assert_eq!(svc.store().only_remote_totals().unwrap(), (2, 305_000));
    (ids, files)
}

fn local(svc: &Service, id: i64) -> Option<Vec<u8>> {
    svc.store().attachment_data(id).unwrap().1
}

fn report(moved: usize, missing: usize) -> MoveReport {
    MoveReport { moved, missing }
}

#[tokio::test]
async fn attachments_come_back() {
    let Ok(url) = std::env::var("RUSTLOOK_TEST_S3") else {
        eprintln!("RUSTLOOK_TEST_S3 not set: test skipped");
        return;
    };
    let svc = service(&url, "back").await;
    let (ids, files) = with_uploaded(&svc).await;
    // Without connection it fails, and nothing is lost.
    change(&svc, |c| c.endpoint = "http://127.0.0.1:1".into());
    assert!(svc.restore_attachments(&|_, _| ()).await.is_err());
    assert_eq!(svc.store().only_remote_totals().unwrap().0, 2);

    // Also with the storage disabled.
    change(&svc, |c| (c.endpoint, c.enabled) = (url.clone(), false));
    let steps = Mutex::new(vec![]);
    let progress = |done, total| steps.lock().unwrap().push((done, total));
    assert_eq!(svc.restore_attachments(&progress).await.unwrap(), report(2, 0));
    assert_eq!(*steps.lock().unwrap(), [(0, 2), (1, 2)]);
    for (id, data) in ids.iter().zip(&files) {
        assert_eq!(local(&svc, *id).as_ref(), Some(data));
    }
    // The next sync does not take them away.
    assert!(svc.settings().storage.keep_local);
    change(&svc, |c| c.enabled = true);
    svc.sync_storage().await.unwrap();
    assert!(local(&svc, ids[0]).is_some());
    assert_eq!(svc.restore_attachments(&|_, _| ()).await.unwrap(), report(0, 0));
}

#[tokio::test]
async fn everything_moves_to_another_bucket() {
    let Ok(url) = std::env::var("RUSTLOOK_TEST_S3") else {
        eprintln!("RUSTLOOK_TEST_S3 not set: test skipped");
        return;
    };
    let svc = service(&url, "move").await;
    let (ids, files) = with_uploaded(&svc).await;
    let shared = svc.share_data(file("año.pdf", b"hola".to_vec())).await.unwrap();
    let old = svc.settings().storage;
    let new = StorageConfig { bucket: "nuevo".into(), prefix: "a/b".into(), ..old.clone() };
    let go = async |c: &StorageConfig, secret| svc.move_storage(c, secret, &|_, _| ()).await;

    // Nothing changes if it cannot be done.
    assert!(go(&old, None).await.is_err());
    assert!(go(&StorageConfig { bucket: "nada".into(), ..new.clone() }, None).await.is_err());
    assert!(go(&new, Some("otra")).await.is_err());
    assert_eq!(svc.settings().storage, old);
    assert_eq!(svc.attachment_content(ids[0]).await.unwrap().1, files[0]);

    // An object that is nowhere does not stop the rest.
    let client = |c: &StorageConfig| {
        rustlook_s3::Client::new(rustlook_s3::Options {
            endpoint: c.endpoint.clone(),
            bucket: c.bucket.clone(),
            path_style: true,
            access_key: c.access_key.clone(),
            secret_key: SECRET.into(),
            ..Default::default()
        })
        .unwrap()
    };
    let key = svc.store().attachment_remote_key(ids[0]).unwrap().unwrap();
    client(&old).delete(&key).await.unwrap();

    assert_eq!(go(&new, Some(SECRET)).await.unwrap(), report(2, 1));
    let now = svc.settings().storage;
    assert_eq!((now.bucket.as_str(), now.prefix.as_str()), ("nuevo", "a/b"));
    assert!(!now.keep_local);
    let key = svc.store().attachment_remote_key(ids[1]).unwrap().unwrap();
    assert!(key.starts_with("a/b/attachments/"), "{key}");
    assert!(client(&new).exists(&key).await.unwrap());
    assert_eq!(svc.attachment_content(ids[1]).await.unwrap().1, files[1]);
    assert!(svc.attachment_content(ids[0]).await.is_err());

    // Shared files have a link to the new one, with the same name; the old link still works.
    let moved = svc.store().shared_file(shared.id).unwrap();
    assert!(moved.url.contains("/nuevo/a/b/shared/"), "{}", moved.url);
    let r = reqwest::get(&moved.url).await.unwrap();
    let disposition = r.headers()["content-disposition"].to_str().unwrap().to_string();
    assert!(disposition.contains("a%C3%B1o.pdf"), "{disposition}");
    assert_eq!(r.headers()["content-type"], "application/pdf");
    assert_eq!(r.text().await.unwrap(), "hola");
    assert_eq!(reqwest::get(&shared.url).await.unwrap().status(), 200);
    assert_eq!(svc.sync_storage().await.unwrap(), Default::default());
}

/// If the bucket was changed without copying, the local copy is not removed until it is in the
/// new one.
#[tokio::test]
async fn local_copies_are_not_lost_after_changing_the_bucket() {
    let Ok(url) = std::env::var("RUSTLOOK_TEST_S3") else {
        eprintln!("RUSTLOOK_TEST_S3 not set: test skipped");
        return;
    };
    let svc = service(&url, "changed").await;
    let (ids, files) = with_uploaded(&svc).await;
    svc.restore_attachments(&|_, _| ()).await.unwrap();
    change(&svc, |c| (c.bucket, c.keep_local) = ("nuevo".into(), false));
    svc.sync_storage().await.unwrap();
    assert_eq!(local(&svc, ids[1]), None);
    assert_eq!(svc.attachment_content(ids[1]).await.unwrap().1, files[1]);
}

#[tokio::test]
async fn shared_files_have_private_links() {
    let Ok(url) = std::env::var("RUSTLOOK_TEST_S3") else {
        eprintln!("RUSTLOOK_TEST_S3 not set: test skipped");
        return;
    };
    let svc = service(&url, "share").await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("informe año 1+1.pdf");
    let data: Vec<u8> = (0..700_000u32).map(|i| i as u8).collect();
    std::fs::write(&path, &data).unwrap();
    let f = svc.share_file(&path, "application/pdf").await.unwrap();
    assert_eq!((f.filename.as_str(), f.size), ("informe año 1+1.pdf", 700_000));

    let r = reqwest::get(&f.url).await.unwrap();
    assert_eq!(r.status(), 200);
    let disposition = r.headers()["content-disposition"].to_str().unwrap().to_string();
    assert!(disposition.contains("informe%20a%C3%B1o%201%2B1.pdf"), "{disposition}");
    assert_eq!(r.bytes().await.unwrap(), data);
    // Without the signature, or with another one, the bucket is closed.
    let (base, _) = f.url.split_once('?').unwrap();
    assert_eq!(reqwest::get(base).await.unwrap().status(), 403);
    let forged = format!("{}0000", &f.url[..f.url.len() - 4]);
    assert_eq!(reqwest::get(forged).await.unwrap().status(), 403);

    let again = svc.renew_link(f.id).await.unwrap();
    assert_eq!(reqwest::get(&again.url).await.unwrap().status(), 200);
    svc.delete_shared_file(f.id).await.unwrap();
    assert_eq!(reqwest::get(&again.url).await.unwrap().status(), 404);
    assert!(svc.store().shared_files().unwrap().is_empty());

    // Files already in memory, and automatic deletion once the link no longer works.
    let f = svc.share_data(file("nota.pdf", b"hola".to_vec())).await.unwrap();
    change(&svc, |c| c.delete_shared_days = 1);
    assert_eq!(svc.sync_storage().await.unwrap().deleted, 0);
    assert_eq!(reqwest::get(&f.url).await.unwrap().text().await.unwrap(), "hola");
}

/// If the bucket no longer has an attachment, it is asked for again to the mail server.
/// The links of a message are signed again when it is sent.
#[tokio::test]
async fn with_mail_servers() {
    let (Ok(url), Ok(imap), Ok(smtp)) = (
        std::env::var("RUSTLOOK_TEST_S3"),
        std::env::var("RUSTLOOK_TEST_IMAP"),
        std::env::var("RUSTLOOK_TEST_SMTP"),
    ) else {
        eprintln!("RUSTLOOK_TEST_S3, _IMAP or _SMTP not set: test skipped");
        return;
    };
    let svc = service(&url, "mail").await;
    change(&svc, |c| c.keep_local = false);
    let mut new = account(Some(&imap));
    let (host, port) = smtp.rsplit_once(':').unwrap();
    new.smtp = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Starttls,
        username: "ana@example.com".into(),
    };
    let acc = svc.add_account(&new, "secreto").await.unwrap();
    svc.sync_account(acc.id).await.unwrap();

    let shared = svc.share_data(file("nota.pdf", b"hola".to_vec())).await.unwrap();
    // The link of an old draft.
    let (base, _) = shared.url.split_once('?').unwrap();
    let old = format!("{base}?X-Amz-Signature=caducada");
    let subject = format!("S3 {} {}", std::process::id(), chrono::Utc::now().timestamp_micros());
    let data: Vec<u8> = (0..9000u32).map(|i| (i * 7) as u8).collect();
    let out = OutgoingMessage {
        to: vec![rustlook_core::Address { name: None, email: "luis@example.com".into() }],
        subject: subject.clone(),
        body_text: format!("Aquí está:\n{old}\n"),
        attachments: vec![file("datos.pdf", data.clone())],
        ..Default::default()
    };
    assert!(svc.send_message(acc.id, &out).await.unwrap().saved_to_sent);
    svc.sync_account(acc.id).await.unwrap();
    let id = {
        let s = svc.store();
        let m = s.search(&subject, None, 5).unwrap().remove(0);
        let text = s.message_body(m.id).unwrap().unwrap().text.unwrap();
        let link = &s.shared_file(shared.id).unwrap().url;
        assert!(!text.contains("caducada") && text.contains(link.as_str()), "{text}");
        s.attachments(m.id).unwrap()[0].id
    };
    assert!(svc.sync_storage().await.unwrap().uploaded >= 1);
    assert!(svc.store().attachment_data(id).unwrap().1.is_none());
    // Another bucket folder does not matter; another bucket does.
    change(&svc, |c| c.bucket = "otro".into());
    assert_eq!(svc.attachment_content(id).await.unwrap().1, data);
}
