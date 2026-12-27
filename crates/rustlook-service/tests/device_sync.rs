// SPDX-License-Identifier: GPL-3.0-or-later
//! Two devices that share a place: a folder on disk always; the MinIO of
//! `scripts/test-s3-server.sh` with `RUSTLOOK_TEST_S3`, and the Dovecot of
//! `scripts/test-imap-server.sh` with `RUSTLOOK_TEST_IMAP`.

use rustlook_core::config::{Config, DeviceSyncConfig, StorageConfig, SyncPlace, Theme};
use rustlook_core::{
    NewAccount, NewRule, NewTemplate, RuleAction, RuleField, Security, ServerConfig,
};
use rustlook_secrets::MemorySecrets;
use rustlook_service::device_sync::Start;
use rustlook_service::{Error, Service};
use std::path::Path;
use std::sync::Arc;

fn device() -> Service {
    Service::in_memory(Arc::new(MemorySecrets::default())).unwrap().with_insecure_tls_for_tests()
}

fn conf(name: &str, place: SyncPlace) -> DeviceSyncConfig {
    DeviceSyncConfig { device_name: name.into(), place, ..Default::default() }
}

fn template(name: &str, body: &str) -> NewTemplate {
    NewTemplate { name: name.into(), body: body.into(), ..Default::default() }
}

fn change(svc: &Service, f: impl Fn(&mut Config)) {
    let new = |c: &Config| {
        let mut c = c.clone();
        f(&mut c);
        Ok(c)
    };
    svc.change_settings(new).unwrap();
}

/// Everything that must happen in any place. It ends with nothing left there.
async fn two_devices(a: &Service, b: &Service, place: impl Fn(&str) -> DeviceSyncConfig) {
    a.store().save_template(&template("Saludo", "Hola")).unwrap();
    change(a, |c| c.appearance.theme = Theme::Dark);
    let code = a.start_device_sync(&place("Torre"), Start::First { replace: true }).await.unwrap();
    assert!(a.device_changes_pending().unwrap());
    let r = a.sync_devices().await.unwrap();
    assert_eq!((r.changed, r.sent), (0, 8));
    assert!(!a.device_changes_pending().unwrap());

    // Neither starting over by mistake nor a code from somewhere else.
    let again = b.start_device_sync(&place("Portátil"), Start::First { replace: false }).await;
    assert!(matches!(again, Err(Error::SyncInUse)));
    let wrong = "0000-0000-0000-0000-0000-0000-0000-0000";
    for code in [wrong, "hola"] {
        let r = b.start_device_sync(&place("Portátil"), Start::Join(code.into())).await;
        assert!(matches!(r, Err(Error::Action(_))));
    }
    assert!(!b.settings().device_sync.enabled && b.device_sync_code().await.unwrap().is_none());

    let same = b.start_device_sync(&place("Portátil"), Start::Join(code.to_lowercase())).await;
    assert_eq!(same.unwrap(), code);
    assert!(b.sync_devices().await.unwrap().changed >= 2);
    assert_eq!(b.settings().appearance.theme, Theme::Dark);
    assert_eq!(b.store().templates().unwrap()[0].content.body, "Hola");
    // Each one keeps its own name.
    assert_eq!(b.settings().device_sync.device_name, "Portátil");
    a.sync_devices().await.unwrap();
    b.sync_devices().await.unwrap();
    for svc in [a, b] {
        let r = svc.sync_devices().await.unwrap();
        assert_eq!((r.changed, r.sent), (0, 0));
        let names: Vec<_> =
            svc.device_sync_status().unwrap().devices.into_iter().map(|d| d.name).collect();
        assert_eq!(names.len(), 2);
    }

    // Back, and only the part that changed.
    b.store().save_template(&template("Saludo", "Buenas")).unwrap();
    assert!(b.device_changes_pending().unwrap());
    assert_eq!(b.sync_devices().await.unwrap().sent, 1);
    assert_eq!(a.sync_devices().await.unwrap().changed, 1);
    assert_eq!(a.store().templates().unwrap()[0].content.body, "Buenas");

    // Forgetting a device that is no longer used.
    let status = a.device_sync_status().unwrap();
    assert!(status.devices[0].this_device);
    a.forget_device(&status.devices[1].id).await.unwrap();
    assert_eq!(a.device_sync_status().unwrap().devices.len(), 1);
    // If it was still in use, it comes back by itself.
    b.sync_devices().await.unwrap();
    a.sync_devices().await.unwrap();
    assert_eq!(a.device_sync_status().unwrap().devices.len(), 2);

    // Stopping on one keeps everything on both.
    assert!(b.stop_device_sync(false).await.unwrap());
    assert!(!b.settings().device_sync.enabled && b.sync_devices().await.is_err());
    assert_eq!(b.store().templates().unwrap().len(), 1);
    a.sync_devices().await.unwrap();
    assert_eq!(a.device_sync_status().unwrap().devices.len(), 1);
    assert_eq!(a.store().templates().unwrap().len(), 1);
    assert!(a.stop_device_sync(true).await.unwrap());
    // Nothing is left: starting again does not ask.
    b.start_device_sync(&place("Portátil"), Start::First { replace: false }).await.unwrap();
    b.stop_device_sync(true).await.unwrap();
}

fn folder_place(dir: &Path) -> impl Fn(&str) -> DeviceSyncConfig {
    let folder = dir.to_str().unwrap().to_string();
    move |name| DeviceSyncConfig { folder: folder.clone(), ..conf(name, SyncPlace::Folder) }
}

#[tokio::test]
async fn in_a_folder() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notas.txt"), "mine").unwrap();
    two_devices(&device(), &device(), folder_place(dir.path())).await;
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(left.len(), 1);
    let gone = DeviceSyncConfig { folder: "/no/such".into(), ..conf("x", SyncPlace::Folder) };
    assert!(device().start_device_sync(&gone, Start::First { replace: true }).await.is_err());
}

#[tokio::test]
async fn nothing_readable_leaves_the_device() {
    let dir = tempfile::tempdir().unwrap();
    let place = folder_place(dir.path());
    let a = device();
    a.store().save_template(&template("Secreto", "palabra-reconocible")).unwrap();
    a.start_device_sync(&place("Torre-reconocible"), Start::First { replace: false })
        .await
        .unwrap();
    a.sync_devices().await.unwrap();
    for f in std::fs::read_dir(dir.path()).unwrap() {
        let data = std::fs::read(f.unwrap().path()).unwrap();
        assert!(!data.windows(11).any(|w| w == b"reconocible"));
    }
}

#[tokio::test]
async fn damaged_files_and_copied_disks() {
    let dir = tempfile::tempdir().unwrap();
    let place = folder_place(dir.path());
    let (a, b) = (device(), device());
    a.store().save_template(&template("Saludo", "Hola")).unwrap();
    let code = a.start_device_sync(&place("A"), Start::First { replace: false }).await.unwrap();
    a.sync_devices().await.unwrap();
    let mail = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|f| f.unwrap().path())
        .find(|p| p.to_str().unwrap().contains(".mail."))
        .unwrap();
    let whole = std::fs::read(&mail).unwrap();
    // Half copied: it is read when it is whole.
    std::fs::write(&mail, &whole[..whole.len() / 2]).unwrap();
    b.start_device_sync(&place("B"), Start::Join(code)).await.unwrap();
    b.sync_devices().await.unwrap();
    assert!(b.store().templates().unwrap().is_empty());
    std::fs::write(&mail, &whole).unwrap();
    b.sync_devices().await.unwrap();
    assert_eq!(b.store().templates().unwrap().len(), 1);

    // `b` is now a copy of the disk of `a`, with its id.
    let id = |s: &Service| s.store().sync_device().unwrap().unwrap().0;
    let mine = id(&a);
    a.sync_devices().await.unwrap();
    assert_eq!(id(&a), mine);
    b.store().set_sync_device(&mine).unwrap();
    // The original goes on writing, so what is there is no longer what the copy knew.
    a.store().save_template(&template("Otra", "Escrita tras copiar el disco")).unwrap();
    assert_eq!(a.sync_devices().await.unwrap().sent, 1);
    b.sync_devices().await.unwrap();
    assert_ne!(id(&b), mine);
    a.sync_devices().await.unwrap();
    assert_eq!(id(&a), mine);
}

#[tokio::test]
async fn in_the_bucket() {
    let Ok(endpoint) = std::env::var("RUSTLOOK_TEST_S3") else { return };
    let (a, b) = (device(), device());
    for svc in [&a, &b] {
        change(svc, |c| {
            c.storage = StorageConfig {
                endpoint: endpoint.clone(),
                bucket: "correo".into(),
                access_key: "rustlook".into(),
                prefix: "dev sync".into(),
                ..Default::default()
            }
        });
        svc.set_storage_secret("secreto123").await.unwrap();
    }
    two_devices(&a, &b, |name| conf(name, SyncPlace::S3)).await;
}

#[tokio::test]
async fn in_the_mail() {
    let Ok(server) = std::env::var("RUSTLOOK_TEST_IMAP") else { return };
    let (host, port) = server.split_once(':').unwrap();
    let email = "marta@example.com";
    let server = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: email.into(),
    };
    let account = NewAccount {
        jmap: None,
        display_name: "Marta".into(),
        email: email.into(),
        imap: server.clone(),
        smtp: server,
        auth: Default::default(),
    };
    let (a, b) = (device(), device());
    let mut folders = Vec::new();
    for svc in [&a, &b] {
        let id = svc.add_account(&account, "secreto").await.unwrap().id;
        svc.sync_account(id).await.unwrap();
        folders = svc.store().folders(id).unwrap();
    }
    let rule = NewRule {
        name: "r".into(),
        account_id: Some(folders[0].account_id),
        field: RuleField::Subject,
        contains: "x".into(),
        action: RuleAction::Move,
        target_folder_id: Some(folders[0].id),
        label_id: None,
    };
    a.store().add_rule(&rule).unwrap();
    let place =
        |name: &str| DeviceSyncConfig { account: email.into(), ..conf(name, SyncPlace::Mail) };
    two_devices(&a, &b, place).await;
    let rules = b.store().rules().unwrap();
    assert_eq!(rules[0].rule.target_folder_id, Some(folders[0].id));
    // Its folder is not among those of the account.
    a.sync_account(folders[0].account_id).await.unwrap();
    let names = a.store().folders(folders[0].account_id).unwrap();
    assert!(!names.iter().any(|f| f.name.contains("Rustlook")));
}
