// SPDX-License-Identifier: GPL-3.0-or-later
//! JMAP accounts against a fake server in memory.

mod fake_jmap;

use fake_jmap::{Fake, TOKEN};
use rustlook_core::{
    Account, Flags, FolderRole, JmapLogin, JmapServer, NewAccount, NewLabel, OutgoingMessage,
    parse_address_list,
};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use rustlook_service::bulk::BulkAction;
use std::sync::Arc;
use std::time::Duration;

fn raw(id: &str, subject: &str) -> String {
    format!(
        "Message-ID: <{id}@example.org>\r\nFrom: Bea <bea@example.org>\r\nTo: ana@example.com\r\n\
         Subject: {subject}\r\nDate: Tue, 1 Dec 2026 10:00:00 +0000\r\n\r\nHola.\r\n"
    )
}

fn new_account(url: &str, login: JmapLogin) -> NewAccount {
    NewAccount {
        display_name: "Ana".into(),
        email: "ana@example.com".into(),
        imap: Default::default(),
        smtp: Default::default(),
        auth: Default::default(),
        jmap: Some(JmapServer { url: url.into(), username: "ana@example.com".into(), login }),
    }
}

async fn setup() -> (Fake, Arc<Service>, Account) {
    let fake = Fake::start().await;
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let account =
        svc.add_account(&new_account(&fake.url, JmapLogin::Password), "secreto").await.unwrap();
    (fake, Arc::new(svc), account)
}

fn folder(svc: &Service, path: &str) -> i64 {
    let folders = svc.store().folders(1).unwrap();
    folders.iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path}")).id
}

fn subjects(svc: &Service, path: &str) -> Vec<String> {
    let folder = folder(svc, path);
    let list = svc.store().messages(folder, 50, 0).unwrap();
    list.into_iter().map(|m| m.subject).collect()
}

fn message(svc: &Service, path: &str, subject: &str) -> i64 {
    let folder = folder(svc, path);
    let list = svc.store().messages(folder, 50, 0).unwrap();
    list.into_iter().find(|m| m.subject == subject).unwrap().id
}

#[tokio::test]
async fn syncs_only_what_changes() {
    let (fake, svc, a) = setup().await;
    let ids: Vec<String> = (0..7)
        .map(|i| fake.db().deliver("m-in", i, &raw(&format!("m{i}"), &format!("Correo {i}"))))
        .collect();
    fake.db().edit(&ids[0], |e| e.keywords = vec!["$seen".into(), "$label1".into()]);

    let r = svc.sync_account(a.id).await.unwrap();
    assert_eq!((r.folders, r.new_messages), (5, 7));
    assert_eq!(subjects(&svc, "INBOX").len(), 7);
    let first = message(&svc, "INBOX", "Correo 0");
    let inbox = folder(&svc, "INBOX");
    {
        let store = svc.store();
        let inbox = store.folder(inbox).unwrap();
        assert_eq!((inbox.role, inbox.unread_count), (Some(FolderRole::Inbox), 6));
        assert!(store.message(first).unwrap().flags.seen);
        assert!(store.message_keywords(first).unwrap().contains("$label1"));
    }

    // Nothing new: the messages are not even listed.
    fake.db().calls.clear();
    let r = svc.sync_account(a.id).await.unwrap();
    assert!(!r.changed(), "{r:?}");
    assert_eq!(fake.db().calls, ["Mailbox/get", "Email/get"]);

    // One arrives, one is read, one is deleted, one is moved and one is in two folders.
    fake.change(|db| {
        db.deliver("m-in", 30, &raw("m9", "Nuevo"));
        db.edit(&ids[1], |e| e.keywords = vec!["$seen".into()]);
        db.destroy(&ids[2]);
        db.edit(&ids[3], |e| e.mailboxes = vec!["m-trash".into()]);
        db.edit(&ids[4], |e| e.mailboxes.push("m-junk".into()));
    });
    fake.db().calls.clear();
    let r = svc.sync_account(a.id).await.unwrap();
    assert_eq!((r.new_messages, r.updated_flags, r.deleted), (3, 1, 2), "{r:?}");
    assert_eq!(subjects(&svc, "INBOX").len(), 6);
    assert_eq!(subjects(&svc, "Trash"), ["Correo 3"]);
    assert_eq!(subjects(&svc, "Junk"), ["Correo 4"]);
    let changes = fake.db().calls.iter().filter(|c| *c == "Email/changes").count();
    assert_eq!(changes, 2, "asked once for all the folders, in two pages");

    // The server no longer remembers the previous state: everything is compared.
    fake.change(|db| {
        db.destroy(&ids[5]);
        db.edit(&ids[6], |e| e.keywords = vec!["$flagged".into()]);
        db.forgotten = 1000;
    });
    let r = svc.sync_account(a.id).await.unwrap();
    assert_eq!((r.new_messages, r.updated_flags, r.deleted), (0, 1, 1), "{r:?}");
}

#[tokio::test]
async fn flags_labels_moves_and_deletions() {
    let (fake, svc, a) = setup().await;
    let ids: Vec<String> = (0..5)
        .map(|i| fake.db().deliver("m-in", i, &raw(&format!("m{i}"), &format!("Correo {i}"))))
        .collect();
    svc.sync_account(a.id).await.unwrap();

    let id = message(&svc, "INBOX", "Correo 0");
    let flags = Flags { seen: true, flagged: true, ..Default::default() };
    svc.set_message_flags(id, flags).await.unwrap();
    assert_eq!(fake.db().emails[&ids[0]].keywords, ["$flagged", "$seen"]);
    // Only what was changed here goes: the star, taken off elsewhere, does not come back.
    fake.change(|db| db.edit(&ids[0], |e| e.keywords = vec!["$answered".into(), "$seen".into()]));
    svc.set_message_flags(id, Flags { seen: false, ..flags }).await.unwrap();
    assert_eq!(fake.db().emails[&ids[0]].keywords, ["$answered"]);
    let label = NewLabel { name: "Viajes".into(), color: "#3584e4".into() };
    let label = svc.store().add_label(&label).unwrap();
    svc.bulk(&[id], BulkAction::AddLabel { label_id: label.id }).await.unwrap();
    assert!(fake.db().emails[&ids[0]].keywords.contains(&label.keyword.to_lowercase()));

    // More than fit in one request.
    let some: Vec<i64> = (1..4).map(|i| message(&svc, "INBOX", &format!("Correo {i}"))).collect();
    let r = svc.bulk(&some, BulkAction::Delete).await.unwrap();
    assert_eq!((r.done, r.failed), (3, 0), "{r:?}");
    for id in &ids[1..4] {
        assert_eq!(fake.db().emails[id].mailboxes, ["m-trash"]);
    }

    // In two folders: deleting it from the Trash leaves the other one.
    fake.change(|db| db.edit(&ids[1], |e| e.mailboxes = vec!["m-trash".into(), "m-in".into()]));
    svc.sync_account(a.id).await.unwrap();
    svc.delete_message(message(&svc, "Trash", "Correo 1")).await.unwrap();
    assert_eq!(fake.db().emails[&ids[1]].mailboxes, ["m-in"]);
    svc.delete_message(message(&svc, "Trash", "Correo 2")).await.unwrap();
    assert!(!fake.db().emails.contains_key(&ids[2]));

    let r = svc.sync_account(a.id).await.unwrap();
    assert_eq!(r.new_messages, 0, "{r:?}");
    assert_eq!(subjects(&svc, "Trash"), ["Correo 3"]);
    assert_eq!(svc.empty_folder(folder(&svc, "Trash")).await.unwrap(), 1);
    assert_eq!(fake.db().emails.len(), 3);

    // Emptying Junk leaves alone what is also in another folder.
    fake.change(|db| {
        db.edit(&ids[0], |e| e.mailboxes = vec!["m-junk".into()]);
        db.edit(&ids[1], |e| e.mailboxes = vec!["m-junk".into(), "m-in".into()]);
    });
    svc.sync_account(a.id).await.unwrap();
    assert_eq!(svc.empty_folder(folder(&svc, "Junk")).await.unwrap(), 2);
    assert!(!fake.db().emails.contains_key(&ids[0]));
    assert_eq!(fake.db().emails[&ids[1]].mailboxes, ["m-in"]);
}

#[tokio::test]
async fn folders() {
    let (fake, svc, a) = setup().await;
    svc.sync_account(a.id).await.unwrap();
    let parent = svc.create_folder(a.id, None, "Año").await.unwrap();
    let child = svc.create_folder(a.id, Some(parent.id), "Viajes").await.unwrap();
    assert!(svc.create_folder(a.id, None, "Año").await.is_err(), "it already exists");
    let find = |name: &str| {
        let db = fake.db();
        let found = db.mailboxes.iter().find(|(_, m)| m["name"] == name);
        found.map(|(id, m)| (id.clone(), m["parentId"].clone()))
    };
    let (parent_id, _) = find("Año").unwrap();
    let (child_id, inside) = find("Viajes").unwrap();
    assert_eq!(inside, parent_id.as_str());

    fake.db().deliver(&child_id, 1, &raw("v", "Billetes"));
    svc.sync_account(a.id).await.unwrap();
    svc.rename_folder(parent.id, "2026").await.unwrap();
    assert_eq!(subjects(&svc, "2026/Viajes"), ["Billetes"], "kept, without downloading it again");
    let r = svc.sync_account(a.id).await.unwrap();
    assert_eq!((r.new_messages, r.deleted), (0, 0), "{r:?}");
    assert_eq!(svc.store().folder(child.id).unwrap().path, "2026/Viajes");

    svc.delete_folder(parent.id).await.unwrap();
    assert!(find("2026").is_none() && find("Viajes").is_none());
    svc.sync_account(a.id).await.unwrap();
    assert_eq!(subjects(&svc, "Trash"), ["Billetes"]);
}

fn letter(to: &str, subject: &str) -> OutgoingMessage {
    OutgoingMessage {
        to: parse_address_list(to).unwrap(),
        subject: subject.into(),
        body_text: "Hola.".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn sends_and_keeps_a_copy() {
    let (fake, svc, a) = setup().await;
    let original = fake.db().deliver("m-in", 1, &raw("pregunta", "¿Vienes?"));
    svc.sync_account(a.id).await.unwrap();
    let out = OutgoingMessage {
        bcc: parse_address_list("carla@example.org").unwrap(),
        in_reply_to: Some("<pregunta@example.org>".into()),
        ..letter("bea@example.org", "Sí")
    };
    let r = svc.send_message(a.id, &out).await.unwrap();
    assert!(r.saved_to_sent);
    {
        let db = fake.db();
        let (from, to, raw) = &db.sent[0];
        assert_eq!(from, "ana@example.com");
        assert_eq!(to, &["bea@example.org", "carla@example.org"]);
        assert!(!String::from_utf8_lossy(raw).contains("carla"), "Bcc stays secret");
        let copy = db.emails.values().find(|e| e.raw == *raw).unwrap();
        assert_eq!(
            (&copy.mailboxes[..], &copy.keywords[..]),
            (&["m-sent".into()][..], &["$seen".into()][..])
        );
        assert!(db.emails[&original].keywords.contains(&"$answered".into()));
    }

    // Refused: the error is told and nothing is left behind.
    let before = fake.db().emails.len();
    let e = svc.send_message(a.id, &letter("nadie@example.org", "x")).await.unwrap_err();
    assert!(e.to_string().contains("no such recipient"), "{e}");
    assert_eq!(fake.db().emails.len(), before);

    // From an address the server does not know.
    let alias = parse_address_list("otra@example.com").unwrap();
    svc.store().set_aliases(a.id, &alias).unwrap();
    let out = OutgoingMessage { from: Some("otra@example.com".into()), ..letter("b@b.es", "x") };
    let e = svc.send_message(a.id, &out).await.unwrap_err();
    assert!(e.to_string().contains("otra@example.com"), "{e}");
    assert_eq!(fake.db().sent.len(), 1);
}

#[tokio::test]
async fn read_receipts() {
    let (fake, svc, a) = setup().await;
    let raw = format!(
        "Return-Path: <bea@example.org>\r\nDisposition-Notification-To: bea@example.org\r\n{}",
        raw("acuse", "¿Lo has visto?")
    );
    let original = fake.db().deliver("m-in", 1, &raw);
    svc.sync_account(a.id).await.unwrap();
    svc.answer_receipt(message(&svc, "INBOX", "¿Lo has visto?"), true).await.unwrap();
    let db = fake.db();
    let (from, to, raw) = &db.sent[0];
    assert_eq!((from.as_str(), &to[..]), ("ana@example.com", &["bea@example.org".to_string()][..]));
    assert!(String::from_utf8_lossy(raw).contains("disposition-notification"));
    assert!(db.emails[&original].keywords.contains(&"$mdnsent".into()));
    assert_eq!(db.emails.len(), 1, "no copy of the receipt is kept");
}

#[tokio::test]
async fn drafts() {
    let (fake, svc, a) = setup().await;
    svc.sync_account(a.id).await.unwrap();
    let id = svc.save_draft(a.id, &letter("b@b.es", "Uno"), None).await.unwrap();
    // The same again: the server says it already has it, and it must not be lost.
    for subject in ["Dos", "Dos"] {
        svc.save_draft(a.id, &letter("b@b.es", subject), Some(&id)).await.unwrap();
        svc.sync_account(a.id).await.unwrap();
        assert_eq!(subjects(&svc, "Drafts"), [subject]);
    }
    assert_eq!(fake.db().emails.values().next().unwrap().mailboxes, ["m-drafts"]);
    fake.db().searches_headers = false;
    svc.discard_draft(a.id, &id).await.unwrap();
    assert!(fake.db().emails.is_empty());
}

#[tokio::test]
async fn notices_of_changes() {
    let (fake, svc, a) = setup().await;
    let id = fake.db().deliver("m-in", 1, &raw("a", "Uno"));
    svc.sync_account(a.id).await.unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let watch = tokio::spawn({
        let svc = svc.clone();
        // Too long to be the periodic look.
        async move { svc.watch_mail_every(1, tx, Duration::from_secs(600)).await }
    });
    let mut next = async || {
        tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap().folders
    };
    assert_eq!(next().await, Some(vec!["INBOX".to_string()]), "what arrived before");
    fake.change(|db| db.deliver("m-junk", 2, &raw("b", "Dos")));
    assert_eq!(next().await, Some(vec!["Junk".to_string()]));
    fake.change(|db| db.edit(&id, |e| e.mailboxes = vec!["m-trash".into()]));
    assert_eq!(next().await, Some(vec!["INBOX".to_string(), "Trash".to_string()]));
    let r = svc.sync_folders(a.id, Some(&["Trash".to_string()])).await.unwrap();
    assert_eq!((r.folders, r.new_messages), (1, 1));
    watch.abort();
}

#[tokio::test]
async fn signing_in() {
    let (fake, svc, a) = setup().await;
    svc.update_account(a.id, &new_account(&fake.url, JmapLogin::Token), Some(TOKEN)).await.unwrap();
    svc.sync_account(a.id).await.unwrap();
    svc.update_account(a.id, &new_account(&fake.url, JmapLogin::Token), Some("otro"))
        .await
        .unwrap();
    let e = svc.sync_account(a.id).await.unwrap_err();
    assert!(matches!(e, rustlook_service::Error::Mail(rustlook_mail::Error::Auth)), "{e}");
}

#[tokio::test]
async fn devices_sync_through_the_mail() {
    use rustlook_core::config::{DeviceSyncConfig, SyncPlace};
    use rustlook_service::device_sync::Start;

    let (fake, a, account) = setup().await;
    let b = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    b.add_account(&new_account(&fake.url, JmapLogin::Password), "secreto").await.unwrap();
    let conf = DeviceSyncConfig {
        place: SyncPlace::Mail,
        account: account.email.clone(),
        ..Default::default()
    };
    let note = |body: &str| rustlook_core::NewNote { body: body.into(), ..Default::default() };
    a.store().add_note(&note("uno")).unwrap();
    let code = a.start_device_sync(&conf, Start::First { replace: false }).await.unwrap();
    a.sync_devices().await.unwrap();
    b.start_device_sync(&conf, Start::Join(code)).await.unwrap();
    b.sync_devices().await.unwrap();
    b.store().add_note(&note("dos")).unwrap();
    b.sync_devices().await.unwrap();
    a.sync_devices().await.unwrap();
    let sort = rustlook_core::config::NoteSort::Title;
    assert_eq!(a.store().notes(&Default::default(), sort).unwrap().len(), 2);
    // Each file is replaced, not piled up; and the folder is not shown.
    a.sync_account(account.id).await.unwrap();
    assert!(!a.store().folders(account.id).unwrap().iter().any(|f| f.name.contains("Rustlook")));
    assert!(a.stop_device_sync(true).await.unwrap());
}
