// SPDX-License-Identifier: GPL-3.0-or-later
//! Read receipts from end to end, with the servers of `scripts/test-smtp-server.py` and
//! `scripts/test-imap-server.sh`. Skipped if `RUSTLOOK_TEST_SMTP` or `RUSTLOOK_TEST_IMAP` are
//! missing.

use rustlook_core::config::{Config, ReceiptPolicy, ReceiptsConfig};
use rustlook_core::{
    Account, Address, FolderRole, NewAccount, OutgoingMessage, ReceiptAnswer, ReceiptKind,
    Security, ServerConfig,
};
use rustlook_mail::receipt;
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

const USER: &str = "ana@example.com";
const ALIAS: &str = "ventas@example.com";

fn server(var: &str, security: Security) -> Option<ServerConfig> {
    let addr = std::env::var(var).ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    let port = port.parse().ok()?;
    Some(ServerConfig { host: host.into(), port, security, username: USER.into() })
}

async fn service() -> Option<(Service, Account)> {
    let (Some(imap), Some(smtp)) = (
        server("RUSTLOOK_TEST_IMAP", Security::Tls),
        server("RUSTLOOK_TEST_SMTP", Security::Starttls),
    ) else {
        eprintln!("test servers not set: test skipped");
        return None;
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    let new = NewAccount {
        display_name: "Ana".into(),
        email: USER.into(),
        imap,
        smtp,
        auth: Default::default(),
        jmap: None,
    };
    let account = svc.add_account(&new, "secreto").await.unwrap();
    let alias = Address { name: None, email: ALIAS.into() };
    svc.store().set_aliases(account.id, &[alias]).unwrap();
    Some((svc, account))
}

async fn deliver(svc: &Service, account: &Account, raw: &str) {
    let mut c = svc.imap_connect(account).await.unwrap();
    c.append("INBOX", None, raw.as_bytes()).await.unwrap();
    c.logout().await.unwrap();
    svc.sync_account(account.id).await.unwrap();
}

/// What the SMTP server has received with that text.
fn received(text: &str) -> Vec<String> {
    let outdir = std::env::var("RUSTLOOK_SMTP_DIR").unwrap_or("/tmp/rustlook-smtp".into());
    std::fs::read_dir(outdir)
        .unwrap()
        .filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok())
        .filter(|raw| raw.contains(text))
        .collect()
}

fn find(svc: &Service, subject: &str, role: FolderRole) -> i64 {
    let store = svc.store();
    let found = store.search(subject, None, 10).unwrap();
    found.iter().find(|m| store.folder(m.folder_id).unwrap().role == Some(role)).unwrap().id
}

#[tokio::test]
async fn sends_it_only_when_told_and_only_once() {
    let Some((svc, account)) = service().await else { return };
    let tag = format!("acuse{}", std::process::id());
    let message = |n: u32| {
        format!(
            "From: José <jose@example.org>\r\nTo: {ALIAS}\r\nSubject: Plan {tag}n{n}\r\n\
             Message-ID: <{tag}.{n}@example.org>\r\n\
             Disposition-Notification-To: jose@example.org\r\n\r\nHola\r\n"
        )
    };
    for n in 1..=2 {
        deliver(&svc, &account, &message(n)).await;
    }
    let ids = [1, 2].map(|n| find(&svc, &format!("{tag}n{n}"), FolderRole::Inbox));
    let request = svc.receipts(ids[0]).unwrap().request.unwrap();
    assert_eq!((request.to[0].email.as_str(), request.elsewhere), ("jose@example.org", false));
    assert_eq!(request.answer, None);
    assert!(received(&tag).is_empty(), "nothing goes out by itself");

    // Twice at once: only one is sent.
    let (a, b) = tokio::join!(svc.answer_receipt(ids[0], true), svc.answer_receipt(ids[0], true));
    assert_eq!([&a, &b].iter().filter(|r| r.is_ok()).count(), 1, "{a:?} {b:?}");
    let answer = |id| svc.receipts(id).unwrap().request.unwrap().answer;
    assert_eq!(answer(ids[0]), Some(ReceiptAnswer::Sent));
    let sent = received(&format!("{tag}.1@example.org"));
    assert_eq!(sent.len(), 1);
    let (envelope, raw) = sent[0].split_once("X-Envelope-To: ").unwrap();
    assert!(!envelope.contains('@'), "the envelope has no sender: {envelope}");
    let (to, raw) = raw.split_once("\r\n").unwrap();
    assert_eq!(to, "jose@example.org");
    let original = format!("<{tag}.1@example.org>");
    assert_eq!(receipt::read(raw.as_bytes()), Some((original, ReceiptKind::Displayed)));
    assert!(raw.contains(&format!("Final-Recipient: rfc822;{ALIAS}")), "{raw}");

    svc.answer_receipt(ids[1], false).await.unwrap();
    assert_eq!(answer(ids[1]), Some(ReceiptAnswer::Declined));
    assert!(svc.answer_receipt(ids[1], true).await.is_err(), "already decided");
    assert!(received(&format!("{tag}.2@example.org")).is_empty());

    // Another program, or Rustlook on another computer, sees that it is settled.
    let (other, account) = service().await.unwrap();
    other.sync_account(account.id).await.unwrap();
    let id = find(&other, &format!("{tag}n2"), FolderRole::Inbox);
    assert_eq!(other.receipts(id).unwrap().request, None);
}

#[tokio::test]
async fn asks_for_one_and_notes_it() {
    let Some((svc, account)) = service().await else { return };
    svc.sync_account(account.id).await.unwrap();
    let tag = format!("pide{}", std::process::id());
    let out = OutgoingMessage {
        to: vec![Address { name: None, email: "jose@example.org".into() }],
        subject: format!("Oferta {tag}"),
        body_text: "Hola".into(),
        request_receipt: true,
        ..Default::default()
    };
    // The draft keeps it.
    let draft = svc.save_draft(account.id, &out, None).await.unwrap();
    svc.sync_account(account.id).await.unwrap();
    let id = find(&svc, &tag, FolderRole::Drafts);
    assert!(svc.open_draft(id).unwrap().0.request_receipt);
    svc.discard_draft(account.id, &draft).await.unwrap();

    let sent = svc.send_tracked(account.id, &out, Some(3)).await.unwrap();
    svc.sync_account(account.id).await.unwrap();
    let id = find(&svc, &tag, FolderRole::Sent);
    let r = svc.receipts(id).unwrap();
    assert!(r.requested && r.received.is_empty() && r.request.is_none(), "{r:?}");

    let original = sent.message_id.unwrap();
    let from = Address { name: Some("José".into()), email: "jose@example.org".into() };
    let contents = receipt::Contents {
        to: &[account.address()],
        subject: format!("Leído {tag}"),
        text: "Leído".into(),
        original_id: &original,
        original: b"",
        user_agent: false,
    };
    let raw = receipt::build(&from, &contents).unwrap().formatted();
    deliver(&svc, &account, &String::from_utf8(raw).unwrap()).await;
    let r = svc.receipts(id).unwrap();
    assert_eq!((r.received.len(), r.received[0].kind), (1, ReceiptKind::Displayed));
    assert_eq!(r.received[0].from, from);
    svc.check_follow_ups().await.unwrap();
    assert_eq!(svc.follow_ups(true).unwrap().len(), 1, "a receipt is not a reply");
}

#[tokio::test]
async fn can_be_turned_off() {
    let Some((svc, account)) = service().await else { return };
    let tag = format!("nunca{}", std::process::id());
    let raw = format!(
        "From: jose@example.org\r\nTo: {USER}\r\nSubject: {tag}\r\nMessage-ID: <{tag}@x.org>\r\n\
         Disposition-Notification-To: espia@example.net\r\n\r\nHola\r\n"
    );
    deliver(&svc, &account, &raw).await;
    let id = find(&svc, &tag, FolderRole::Inbox);
    assert!(svc.receipts(id).unwrap().request.unwrap().elsewhere);
    svc.set_settings(&Config {
        receipts: ReceiptsConfig { answer: ReceiptPolicy::Never, ..Default::default() },
        ..Default::default()
    });
    assert_eq!(svc.receipts(id).unwrap().request, None);
    assert!(svc.answer_receipt(id, true).await.is_err());
}
