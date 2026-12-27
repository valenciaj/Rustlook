// SPDX-License-Identifier: GPL-3.0-or-later
//! Drafts against a real IMAP server. Skipped if `RUSTLOOK_TEST_IMAP` is not set.

use rustlook_core::{Address, FolderRole, NewAccount, OutgoingMessage, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

#[tokio::test]
async fn save_update_open_and_discard_draft() {
    let Some(addr) = std::env::var("RUSTLOOK_TEST_IMAP").ok() else { return };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let srv = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: "ana@example.com".into(),
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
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
    let tag = format!("Borrador{}", std::process::id());
    let drafts_folder = || {
        svc.store()
            .folders(acc.id)
            .unwrap()
            .into_iter()
            .find(|f| f.role == Some(FolderRole::Drafts))
            .unwrap()
    };
    let in_drafts = |svc: &Service| {
        let f = drafts_folder();
        svc.store()
            .messages(f.id, 500, 0)
            .unwrap()
            .into_iter()
            .filter(|m| m.subject.contains(&tag))
            .collect::<Vec<_>>()
    };

    let ventas = Address { name: None, email: "ventas@example.com".into() };
    svc.store().set_aliases(acc.id, &[ventas]).unwrap();

    // First save, without recipients.
    let mut out = OutgoingMessage {
        subject: format!("{tag} v1"),
        body_text: "primera".into(),
        ..Default::default()
    };
    let id = svc.save_draft(acc.id, &out, None).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(in_drafts(&svc).len(), 1);

    // Second save: replaces the first.
    out.subject = format!("{tag} v2");
    out.to = vec![Address { name: None, email: "pepe@example.org".into() }];
    out.body_text = "segunda".into();
    // With formatting, an embedded image and a file.
    out.body_html = Some("<p><b>segunda</b> <img src=\"cid:i1@example.com\"></p>".into());
    let file = |name: &str, content_id: Option<&str>| rustlook_core::AttachmentData {
        filename: Some(name.into()),
        content_type: "image/png".into(),
        content_id: content_id.map(str::to_string),
        data: name.as_bytes().to_vec(),
    };
    out.attachments = vec![file("a.png", Some("i1@example.com")), file("b.png", None)];
    out.from = Some("ventas@example.com".into());
    let id2 = svc.save_draft(acc.id, &out, Some(&id)).await.unwrap();
    assert_eq!(id, id2);
    svc.sync_account(acc.id).await.unwrap();
    let list = in_drafts(&svc);
    assert_eq!(list.len(), 1);
    assert!(list[0].subject.ends_with("v2"));
    assert!(list[0].flags.draft);

    // Open to keep editing.
    let (opened, opened_id) = svc.open_draft(list[0].id).unwrap();
    assert_eq!(opened_id.as_deref(), Some(id.as_str()));
    assert_eq!(opened.to[0].email, "pepe@example.org");
    assert!(opened.body_text.contains("segunda"));
    assert_eq!(opened.body_html.as_deref().map(str::trim), out.body_html.as_deref());
    assert_eq!(opened.attachments, out.attachments);
    assert_eq!(opened.from.as_deref(), Some("ventas@example.com"));

    // Discard.
    svc.discard_draft(acc.id, &id).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert!(in_drafts(&svc).is_empty());
}
