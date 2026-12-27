// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use rustlook_core::{Address, AutoReply, NewScheduled, OutgoingMessage};
use rustlook_secrets::MemorySecrets;

const PASSWORD: &str = "una contraseña";

/// A computer: its data folder, its keyring and its settings.
struct Computer {
    dir: tempfile::TempDir,
    secrets: Arc<dyn SecretStore>,
}

impl Computer {
    fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap(), secrets: Arc::new(MemorySecrets::default()) }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    async fn restore(&self, file: &Path) -> Result<()> {
        prepare_restore(&self.path("data"), self.secrets.as_ref(), file, PASSWORD).await
    }

    async fn apply(&self) -> Result<bool> {
        apply_restore(&self.path("data"), self.secrets.clone(), &self.path("config.toml")).await
    }

    async fn open(&self) -> Service {
        let svc = Service::open(&self.path("data"), self.secrets.clone()).await.unwrap();
        svc.set_config_file(self.path("config.toml"));
        svc.set_settings(&config::load(&self.path("config.toml")).unwrap());
        svc
    }

    async fn secret(&self, kind: SecretKind) -> Option<String> {
        self.secrets.get(&kind).await.unwrap()
    }
}

fn account(email: &str) -> rustlook_core::NewAccount {
    rustlook_core::NewAccount { email: email.into(), ..crate::tests::new_account() }
}

fn password_of(account_id: i64) -> SecretKind {
    SecretKind::AccountPassword { account_id }
}

fn set_page_size(svc: &Service, n: u32) {
    svc.change_settings(|c| {
        let mut c = c.clone();
        c.mail.page_size = n;
        Ok(c)
    })
    .unwrap();
}

fn emails(svc: &Service) -> Vec<String> {
    svc.store().accounts().unwrap().into_iter().map(|a| a.email).collect()
}

#[tokio::test]
async fn moves_to_another_computer() {
    let (old, new) = (Computer::new(), Computer::new());
    let file = old.path("copia.rustlook-backup");
    let svc = old.open().await;
    let a = svc.add_account(&account("ana@example.com"), "clave de ana").await.unwrap();
    svc.generate_pgp_key("Ana", "ana@example.com").await.unwrap();
    svc.set_storage_secret("clave s3").await.unwrap();
    set_page_size(&svc, 300);
    assert!(svc.back_up(&file, "corta").await.is_err());
    svc.back_up(&file, PASSWORD).await.unwrap();
    assert!(!old.path("data").join(TEMP_FILE).exists());

    let s = read(&file, PASSWORD).await.unwrap();
    assert_eq!((s.accounts, s.messages), (vec!["ana@example.com".to_string()], 0));
    assert!(read(&file, "otra contraseña").await.is_err());

    // Nothing to apply, and a wrong password leaves nothing behind.
    assert!(!new.apply().await.unwrap());
    let wrong =
        prepare_restore(&new.path("data"), new.secrets.as_ref(), &file, "otra contraseña").await;
    assert!(wrong.is_err());
    assert!(!new.apply().await.unwrap());
    assert_eq!(new.secret(SecretKind::DatabaseKey).await, None);

    new.restore(&file).await.unwrap();
    assert!(new.apply().await.unwrap());
    assert!(!new.apply().await.unwrap());
    let svc = new.open().await;
    assert_eq!(emails(&svc), ["ana@example.com"]);
    assert_eq!(svc.account_password(a.id).await.unwrap(), "clave de ana");
    assert!(svc.has_storage_secret().await.unwrap());
    assert_eq!(svc.settings().mail.page_size, 300);
    let key = svc.store().crypto_keys().unwrap()[0].id;
    let kind = SecretKind::CryptoSecret { key_id: key };
    assert_eq!(new.secret(kind.clone()).await, old.secret(kind).await);
    // Each computer keeps its own key, and there is nothing to undo.
    assert_ne!(
        new.secret(SecretKind::DatabaseKey).await,
        old.secret(SecretKind::DatabaseKey).await
    );
    assert_eq!(svc.replaced_data(), None);
    assert_eq!(svc.store().backup_extras().unwrap(), None);
}

#[tokio::test]
async fn restore_and_undo() {
    let c = Computer::new();
    let file = c.path("copia");
    let svc = c.open().await;
    let ana = svc.add_account(&account("ana@example.com"), "ana 1").await.unwrap();
    set_page_size(&svc, 300);
    svc.back_up(&file, PASSWORD).await.unwrap();

    // Changes after the backup.
    svc.update_account(ana.id, &account("ana@example.com"), Some("ana 2")).await.unwrap();
    let luis = svc.add_account(&account("luis@example.com"), "luis").await.unwrap();
    set_page_size(&svc, 400);
    c.restore(&file).await.unwrap();
    assert_eq!(emails(&svc).len(), 2, "nothing changes until the restart");
    drop(svc);

    assert!(c.apply().await.unwrap());
    let svc = c.open().await;
    assert_eq!(emails(&svc), ["ana@example.com"]);
    assert_eq!(svc.settings().mail.page_size, 300);
    assert_eq!(c.secret(password_of(ana.id)).await.unwrap(), "ana 1");
    assert_eq!(c.secret(password_of(luis.id)).await, None);
    assert!(svc.replaced_data().unwrap() > 0);
    svc.undo_restore().unwrap();
    drop(svc);

    assert!(c.apply().await.unwrap());
    let svc = c.open().await;
    assert_eq!(emails(&svc), ["ana@example.com", "luis@example.com"]);
    assert_eq!(svc.settings().mail.page_size, 400);
    assert_eq!(c.secret(password_of(ana.id)).await.unwrap(), "ana 2");
    assert_eq!(c.secret(password_of(luis.id)).await.unwrap(), "luis");
    // The restored one is kept in turn, until it is deleted.
    svc.delete_replaced_data().unwrap();
    assert_eq!(svc.replaced_data(), None);
    assert!(svc.undo_restore().is_err());
}

#[tokio::test]
async fn an_interrupted_restore_is_finished() {
    let c = Computer::new();
    let file = c.path("copia");
    let svc = c.open().await;
    let ana = svc.add_account(&account("ana@example.com"), "ana 1").await.unwrap();
    svc.back_up(&file, PASSWORD).await.unwrap();
    svc.update_account(ana.id, &account("ana@example.com"), Some("ana 2")).await.unwrap();
    drop(svc);
    c.restore(&file).await.unwrap();

    // The settings cannot be written: it stops with the keyring already changed.
    std::fs::create_dir(c.path("config.toml")).unwrap();
    assert!(c.apply().await.is_err());
    assert_eq!(c.secret(password_of(ana.id)).await.unwrap(), "ana 1");
    std::fs::remove_dir(c.path("config.toml")).unwrap();
    assert!(c.apply().await.unwrap());

    // Undoing gives back the password from before, not the one half restored.
    c.open().await.undo_restore().unwrap();
    assert!(c.apply().await.unwrap());
    assert_eq!(c.secret(password_of(ana.id)).await.unwrap(), "ana 2");

    // Interrupted between the two renames.
    let data = c.path("data");
    c.open().await.undo_restore().unwrap();
    Store::open(data.join(PENDING_FILE), &c.secret(SecretKind::DatabaseKey).await.unwrap())
        .unwrap()
        .set_backup_extras(None)
        .unwrap();
    std::fs::rename(data.join(DB_FILE), data.join(PREVIOUS_FILE)).unwrap();
    assert!(c.apply().await.unwrap());
    assert_eq!(emails(&c.open().await), ["ana@example.com"]);
}

#[tokio::test]
async fn restores_when_the_key_was_lost() {
    let c = Computer::new();
    let file = c.path("copia");
    let svc = c.open().await;
    svc.add_account(&account("ana@example.com"), "ana").await.unwrap();
    svc.back_up(&file, PASSWORD).await.unwrap();
    drop(svc);
    c.secrets.delete(&SecretKind::DatabaseKey).await.unwrap();
    assert!(Service::open(&c.path("data"), c.secrets.clone()).await.is_err());

    c.restore(&file).await.unwrap();
    assert!(c.apply().await.unwrap());
    let svc = c.open().await;
    assert_eq!(emails(&svc), ["ana@example.com"]);
    // The unreadable database is set aside, not deleted.
    assert_eq!(svc.replaced_data(), None);
    let names = std::fs::read_dir(c.path("data")).unwrap();
    assert!(names.flatten().any(|e| e.file_name().to_string_lossy().contains("unreadable")));
}

#[tokio::test]
async fn nothing_is_sent_twice() {
    let c = Computer::new();
    let file = c.path("copia");
    let svc = c.open().await;
    let a = svc.add_account(&account("ana@example.com"), "ana").await.unwrap();
    let now = Utc::now();
    for minutes in [-5, 60] {
        let new = NewScheduled {
            message: OutgoingMessage {
                to: vec![Address { name: None, email: "luis@example.com".into() }],
                ..Default::default()
            },
            send_at: now + chrono::Duration::minutes(minutes),
            follow_up_days: None,
        };
        svc.store().add_scheduled(a.id, &new).unwrap();
    }
    let reply = AutoReply { enabled: true, body: "De vacaciones".into(), ..Default::default() };
    svc.store().set_autoreply(a.id, &reply).unwrap();
    svc.back_up(&file, PASSWORD).await.unwrap();
    drop(svc);
    c.restore(&file).await.unwrap();
    c.apply().await.unwrap();
    let svc = c.open().await;
    assert!(svc.store().due_scheduled(now).unwrap().is_empty());
    let later = now + chrono::Duration::hours(2);
    assert_eq!(svc.store().due_scheduled(later).unwrap().len(), 1);
    // The backup is recent: the auto-reply goes on.
    assert!(svc.store().autoreply(a.id).unwrap().enabled);
    svc.store().stop_old_sends(now, true).unwrap();
    assert!(!svc.store().autoreply(a.id).unwrap().enabled);
}

#[tokio::test]
async fn automatic_backups() {
    let c = Computer::new();
    let folder = c.path("copias");
    let svc = c.open().await;
    let set = |auto, keep| {
        let mut s = Config::default();
        s.backup.auto = auto;
        s.backup.keep = keep;
        s.backup.folder = folder.to_str().unwrap().into();
        svc.set_settings(&s);
    };
    assert_eq!(svc.auto_back_up().await.unwrap(), None);
    set(true, 2);
    // Neither folder nor password yet.
    assert!(svc.auto_back_up().await.is_err());
    std::fs::create_dir(&folder).unwrap();
    assert!(svc.auto_back_up().await.is_err());
    assert!(svc.set_backup_password("corta").await.is_err());
    svc.set_backup_password(PASSWORD).await.unwrap();

    let first = svc.auto_back_up().await.unwrap().unwrap();
    assert_eq!(read(&first.path, PASSWORD).await.unwrap().messages, 0);
    assert_eq!(svc.auto_back_up().await.unwrap(), None, "not due until tomorrow");

    // Older ones: only this computer's are deleted, and one from the future does not count.
    let prefix = svc.backup_prefix().await.unwrap();
    std::fs::remove_file(&first.path).unwrap();
    for name in [
        format!("{prefix}2026-01-01T000000Z.{EXTENSION}"),
        format!("{prefix}2026-01-02T000000Z.{EXTENSION}"),
        format!("{prefix}2199-01-01T000000Z.{EXTENSION}"),
        format!("rustlook-00000000-2026-01-01T000000Z.{EXTENSION}"),
        "foto.jpg".to_string(),
    ] {
        std::fs::write(folder.join(name), "x").unwrap();
    }
    let made = svc.auto_back_up().await.unwrap().unwrap();
    let all = svc.backups().await.unwrap();
    assert_eq!((all.len(), &all[0]), (2, &made));
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 5);

    // The password travels with the backup.
    let other = Computer::new();
    other.restore(&made.path).await.unwrap();
    other.apply().await.unwrap();
    assert!(other.open().await.has_backup_password().await.unwrap());
}

#[tokio::test]
async fn the_other_devices_do_not_undo_a_restore() {
    use crate::device_sync::Start;
    use rustlook_core::config::{DeviceSyncConfig, SyncPlace};

    let c = Computer::new();
    let (file, place) = (c.path("copia"), c.path("compartida"));
    std::fs::create_dir(&place).unwrap();
    let conf = DeviceSyncConfig {
        place: SyncPlace::Folder,
        folder: place.to_str().unwrap().into(),
        ..Default::default()
    };
    let other = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let note = rustlook_core::NewNote { body: "importante".into(), ..Default::default() };
    let notes = |svc: &Service| {
        svc.store().notes(&Default::default(), rustlook_core::config::NoteSort::Title).unwrap()
    };
    let svc = c.open().await;
    svc.store().add_note(&note).unwrap();
    let code = svc.start_device_sync(&conf, Start::First { replace: false }).await.unwrap();
    svc.sync_devices().await.unwrap();
    svc.back_up(&file, PASSWORD).await.unwrap();
    other.start_device_sync(&conf, Start::Join(code.clone())).await.unwrap();
    other.sync_devices().await.unwrap();
    let id = notes(&other)[0].id;
    other.store().delete_note(id).unwrap();
    other.sync_devices().await.unwrap();
    svc.sync_devices().await.unwrap();
    assert!(notes(&svc).is_empty());
    drop(svc);

    c.restore(&file).await.unwrap();
    c.apply().await.unwrap();
    let svc = c.open().await;
    assert!(!svc.settings().device_sync.enabled && svc.sync_devices().await.is_err());
    assert_eq!(notes(&svc).len(), 1);
    // On starting again, what was restored comes back on all of them.
    svc.start_device_sync(&conf, Start::Join(code)).await.unwrap();
    svc.sync_devices().await.unwrap();
    other.sync_devices().await.unwrap();
    assert_eq!((notes(&svc).len(), notes(&other).len()), (1, 1));
}
