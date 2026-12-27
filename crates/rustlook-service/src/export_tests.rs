// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use rustlook_core::{Flags, FolderRole, NewAccount, Security, ServerConfig};
use rustlook_import::{MboxMessage, SourceKind};
use rustlook_secrets::MemorySecrets;
use std::sync::Arc;

fn raw(subject: &str) -> String {
    format!(
        "Message-ID: <{}@example.org>\r\nDate: Mon, 2 Jan 2023 10:00:00 +0000\r\n\
         From: Eva <eva@example.org>\r\nSubject: {subject}\r\n\r\nFrom aquí\r\n",
        subject.len()
    )
}

/// Account with INBOX (2), an empty Archivo, Archivo/Año 2023 (1) and Archivo/a:b (1).
fn service() -> (Service, i64, HashMap<&'static str, i64>) {
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    // Nothing listens there.
    let server = ServerConfig {
        host: "127.0.0.1".into(),
        port: 1,
        security: Security::Tls,
        username: "ana".into(),
    };
    let mut store = svc.store();
    let account = store
        .create_account(&NewAccount {
            auth: Default::default(),
            display_name: "Ana".into(),
            email: "ana@example.com".into(),
            imap: server.clone(),
            smtp: server,
            jmap: None,
        })
        .unwrap()
        .id;
    let mut folders = HashMap::new();
    for (path, name, subjects) in [
        ("INBOX", "INBOX", &["Hola", "Re: ¿qué?"][..]),
        ("Archivo", "Archivo", &[]),
        ("Archivo/A&APE-o 2023", "Año 2023", &["Viejo"]),
        ("Archivo/a:b", "a:b", &["Otro"]),
    ] {
        let role = (path == "INBOX").then_some(FolderRole::Inbox);
        let folder = store.upsert_folder(account, path, name, role).unwrap();
        folders.insert(name, folder);
        for (i, s) in subjects.iter().enumerate() {
            let flags = Flags { seen: i == 0, flagged: i == 0, ..Default::default() };
            let raw = raw(s);
            let mut m = rustlook_mail::parse::parse_message(
                i as u32 + 1,
                flags,
                raw.len() as i64,
                None,
                raw.as_bytes(),
            );
            m.keywords = vec!["$label1".into()];
            store.upsert_message(folder, &m).unwrap();
        }
    }
    drop(store);
    (svc, account, folders)
}

fn go_on(_: ExportProgress) -> bool {
    true
}

/// Paths of the files, relative to `dir`.
fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(d) = pending.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                pending.push(p);
            } else {
                let relative = p.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
                out.push(relative);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn names() {
    assert_eq!(file_name("../../etc/passwd"), "etc passwd");
    assert_eq!(file_name(" .\n."), "");
    assert_eq!(file_name("con"), "_con");
    assert_eq!(file_name("COM1.txt"), "_COM1.txt");
    assert_eq!(file_name("Contrato"), "Contrato");
    assert_eq!(file_name("foto\u{202e}gpj"), "fotogpj");
    assert!(file_name(&"😀".repeat(300)).len() <= MAX_NAME_BYTES);
}

#[tokio::test]
async fn whole_account_can_be_imported_back() {
    let (svc, account, _) = service();
    let dir = tempfile::tempdir().unwrap();
    let steps = std::sync::Mutex::new(Vec::new());
    let source = ExportSource::Account(account);
    let r = svc
        .export_mail(&source, ExportFormat::Mbox, dir.path(), &|p| {
            steps.lock().unwrap().push((p.done, p.total));
            true
        })
        .await
        .unwrap();
    assert_eq!((r.folders, r.exported, r.failed, r.cancelled), (3, 4, 0, false));
    assert_eq!(steps.lock().unwrap().last(), Some(&(4, 4)));
    let root = r.path.unwrap();
    assert_eq!(root, dir.path().join("ana@example.com"));
    assert_eq!(files(&root), ["Archivo/Año 2023.mbox", "Archivo/a b.mbox", "INBOX.mbox"]);

    let back = rustlook_import::open(SourceKind::Mbox, &root, "").unwrap();
    let inbox = back.folders.iter().find(|f| f.path == ["INBOX"]).unwrap();
    let inbox: Vec<MboxMessage> =
        rustlook_import::messages(inbox).unwrap().collect::<rustlook_import::Result<_>>().unwrap();
    assert_eq!(inbox.len(), 2);
    let read = inbox.iter().find(|m| m.seen).unwrap();
    assert_eq!(String::from_utf8_lossy(&read.raw), raw("Hola"));
    assert!(read.flagged && read.keywords == ["$label1"]);

    // Again: next to the first one, which stays as it was.
    let again = svc.export_mail(&source, ExportFormat::Eml, dir.path(), &go_on).await.unwrap();
    let again = again.path.unwrap();
    assert_eq!(again, dir.path().join("ana@example.com (2)"));
    let eml = files(&again);
    assert_eq!(eml.len(), 4);
    let hello = eml.iter().find(|f| f.ends_with(" Hola.eml")).unwrap();
    assert!(hello.starts_with("INBOX/2023-01-0"), "{hello}");
    assert_eq!(std::fs::read_to_string(again.join(hello)).unwrap(), raw("Hola"));
}

#[tokio::test]
async fn folders_and_messages() {
    let (svc, _, folders) = service();
    let dir = tempfile::tempdir().unwrap();
    assert!(svc.has_subfolders(folders["Archivo"]).unwrap());
    assert!(!svc.has_subfolders(folders["INBOX"]).unwrap());

    let alone = ExportSource::Folder { id: folders["Archivo"], subfolders: false };
    let e = svc.export_mail(&alone, ExportFormat::Mbox, dir.path(), &go_on).await.unwrap_err();
    assert!(e.to_string().contains("no mail"), "{e}");
    let tree = ExportSource::Folder { id: folders["Archivo"], subfolders: true };
    let r = svc.export_mail(&tree, ExportFormat::Mbox, dir.path(), &go_on).await.unwrap();
    assert_eq!(files(&r.path.unwrap()), ["Año 2023.mbox", "a b.mbox"]);

    let ids = svc.store().folder_message_ids(folders["INBOX"]).unwrap();
    let mut some = ids.clone();
    some.extend([ids[0], 999]);
    let some = ExportSource::Messages(some);
    let r = svc.export_mail(&some, ExportFormat::Mbox, dir.path(), &go_on).await.unwrap();
    assert_eq!((r.exported, r.failed, r.errors.len()), (2, 1, 1));
    assert_eq!(r.path.unwrap(), dir.path().join("Messages.mbox"));
    let one = ExportSource::Messages(vec![ids[1]]);
    let r = svc.export_mail(&one, ExportFormat::Mbox, dir.path(), &go_on).await.unwrap();
    assert_eq!(r.path.unwrap(), dir.path().join("Re ¿qué.mbox"));

    let missing = dir.path().join("no");
    assert!(svc.export_mail(&one, ExportFormat::Eml, &missing, &go_on).await.is_err());
}

#[tokio::test]
async fn nothing_is_left_of_an_unfinished_export() {
    let (svc, account, folders) = service();
    let dir = tempfile::tempdir().unwrap();
    let source = ExportSource::Account(account);
    let r =
        svc.export_mail(&source, ExportFormat::Eml, dir.path(), &|p| p.done == 0).await.unwrap();
    assert!(r.cancelled && r.path.is_none() && r.exported == 0);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

    // Neither on this computer nor within reach on the server.
    let ids = svc.store().folder_message_ids(folders["INBOX"]).unwrap();
    for id in &ids {
        svc.store().drop_local_copies(*id, false).unwrap();
    }
    let r = svc
        .export_mail(&ExportSource::Messages(ids), ExportFormat::Mbox, dir.path(), &go_on)
        .await
        .unwrap();
    assert_eq!((r.exported, r.failed, r.errors.len()), (0, 2, 1));
    assert!(r.path.is_none());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
