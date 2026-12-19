// SPDX-License-Identifier: GPL-3.0-or-later
//! Etiquetas como palabras clave IMAP contra un servidor real. Se salta si no
//! se define `RUSTLOOK_TEST_IMAP`.

use rustlook_core::{FolderRole, NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

#[tokio::test]
async fn labels_travel_as_imap_keywords() {
    let Some(addr) = std::env::var("RUSTLOOK_TEST_IMAP").ok() else { return };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let srv = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: "ana@example.com".into(),
    };
    let new_service = || {
        Service::in_memory(Arc::new(MemorySecrets::default()))
            .unwrap()
            .with_insecure_tls_for_tests()
    };
    let account = NewAccount {
        auth: Default::default(),
        display_name: "Ana".into(),
        email: "ana@example.com".into(),
        imap: srv.clone(),
        smtp: srv,
    };
    let svc = new_service();
    let acc = svc.add_account(&account, "secreto").await.unwrap();
    svc.sync_account(acc.id).await.unwrap();

    // Llega un mensaje que ya trae una etiqueta de Thunderbird ($label2 = Trabajo).
    let tag = format!("L{}", std::process::id());
    let raw = format!(
        "From: Jefa <jefa@example.com>\r\nTo: ana@example.com\r\nSubject: Informe {tag}\r\n\r\nx\r\n"
    );
    let a = svc.store().account(acc.id).unwrap();
    let mut client = svc.imap_connect(&a).await.unwrap();
    client.append("INBOX", Some("($label2)"), raw.as_bytes()).await.unwrap();
    client.logout().await.unwrap();
    svc.sync_account(acc.id).await.unwrap();

    let labels = svc.store().labels().unwrap();
    let id_of = |name: &str| labels.iter().find(|l| l.name == name).unwrap().id;
    let find = |svc: &Service| {
        let inbox = svc
            .store()
            .folders(acc.id)
            .unwrap()
            .into_iter()
            .find(|f| f.role == Some(FolderRole::Inbox))
            .unwrap();
        svc.store()
            .messages(inbox.id, 500, 0)
            .unwrap()
            .into_iter()
            .find(|m| m.subject.contains(&tag))
            .unwrap()
    };
    let m = find(&svc);
    assert_eq!(m.labels, vec![id_of("Trabajo")]);

    // Cambiar etiquetas aquí las cambia en el servidor.
    svc.set_message_labels(m.id, &[id_of("Importante"), id_of("Por hacer")]).await.unwrap();
    assert!(svc.toggle_message_label(m.id, id_of("Personal")).await.unwrap());
    assert!(!svc.toggle_message_label(m.id, id_of("Por hacer")).await.unwrap());
    let other = new_service();
    let acc2 = other.add_account(&account, "secreto").await.unwrap();
    other.sync_account(acc2.id).await.unwrap();
    let names: Vec<String> = find(&other)
        .labels
        .iter()
        .map(|id| labels.iter().find(|l| l.id == *id).unwrap().name.clone())
        .collect();
    assert_eq!(names, ["Importante", "Personal"]);

    // Y lo que cambia en el servidor llega en la siguiente sincronización.
    other.set_message_labels(find(&other).id, &[]).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert!(find(&svc).labels.is_empty());

    // Marcar como leído no borra las etiquetas del servidor.
    svc.set_message_labels(m.id, &[id_of("Trabajo")]).await.unwrap();
    let flags = rustlook_core::Flags { seen: true, ..find(&svc).flags };
    svc.set_message_flags(m.id, flags).await.unwrap();
    other.sync_account(acc2.id).await.unwrap();
    assert_eq!(find(&other).labels, vec![id_of("Trabajo")]);
    assert!(find(&other).flags.seen);
    svc.set_message_labels(m.id, &[]).await.unwrap();
    other.sync_account(acc2.id).await.unwrap();

    // Solo en local: el servidor no se entera y la sincronización no lo borra.
    let mut conf = svc.settings();
    conf.labels.sync_to_server = false;
    svc.set_settings(&conf);
    svc.set_message_labels(m.id, &[id_of("Más tarde")]).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert_eq!(find(&svc).labels, vec![id_of("Más tarde")]);
    other.sync_account(acc2.id).await.unwrap();
    assert!(find(&other).labels.is_empty());
}
