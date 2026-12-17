// SPDX-License-Identifier: GPL-3.0-or-later
//! Borradores contra un IMAP real. Se salta si no se define `RUSTLOOK_TEST_IMAP`.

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

    // Primer guardado, sin destinatarios.
    let mut out = OutgoingMessage {
        subject: format!("{tag} v1"),
        body_text: "primera".into(),
        ..Default::default()
    };
    let id = svc.save_draft(acc.id, &out, None).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(in_drafts(&svc).len(), 1);

    // Segundo guardado: sustituye al primero.
    out.subject = format!("{tag} v2");
    out.to = vec![Address { name: None, email: "pepe@example.org".into() }];
    out.body_text = "segunda".into();
    let id2 = svc.save_draft(acc.id, &out, Some(&id)).await.unwrap();
    assert_eq!(id, id2);
    svc.sync_account(acc.id).await.unwrap();
    let list = in_drafts(&svc);
    assert_eq!(list.len(), 1);
    assert!(list[0].subject.ends_with("v2"));
    assert!(list[0].flags.draft);

    // Abrir para seguir editando.
    let (opened, opened_id) = svc.open_draft(list[0].id).unwrap();
    assert_eq!(opened_id.as_deref(), Some(id.as_str()));
    assert_eq!(opened.to[0].email, "pepe@example.org");
    assert!(opened.body_text.contains("segunda"));

    // Descartar.
    svc.discard_draft(acc.id, &id).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert!(in_drafts(&svc).is_empty());
}
