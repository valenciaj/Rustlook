// SPDX-License-Identifier: GPL-3.0-or-later
//! Envío real: SMTP de `scripts/test-smtp-server.py` + IMAP de `scripts/test-imap-server.sh`.
//! Se salta si faltan `RUSTLOOK_TEST_SMTP` (STARTTLS, p. ej. 127.0.0.1:1587) o `RUSTLOOK_TEST_IMAP`.

use rustlook_core::{Address, FolderRole, NewAccount, OutgoingMessage, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

const USER: &str = "ana@example.com";
const PASS: &str = "secreto";

fn server(var: &str, security: Security) -> Option<ServerConfig> {
    let addr = std::env::var(var).ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    Some(ServerConfig {
        host: host.into(),
        port: port.parse().ok()?,
        security,
        username: USER.into(),
    })
}

#[tokio::test]
async fn send_reply_and_save_to_sent() {
    let (Some(imap), Some(smtp)) = (
        server("RUSTLOOK_TEST_IMAP", Security::Tls),
        server("RUSTLOOK_TEST_SMTP", Security::Starttls),
    ) else {
        eprintln!("servidores de prueba no definidos: prueba omitida");
        return;
    };
    let outdir = std::env::var("RUSTLOOK_SMTP_DIR").unwrap_or("/tmp/rustlook-smtp".into());

    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    let acc = svc
        .add_account(
            &NewAccount {
                display_name: "Ana".into(),
                email: USER.into(),
                imap,
                smtp,
                auth: Default::default(),
            },
            PASS,
        )
        .await
        .unwrap();

    // Un mensaje en INBOX al que responder.
    let tag = format!("{}", std::process::id());
    let original = format!(
        "From: Pepe <pepe@example.org>\r\nTo: {USER}\r\nSubject: Pregunta {tag}\r\n\
         Message-ID: <orig{tag}@example.org>\r\n\r\n¿Vienes?\r\n"
    );
    let mut c = svc.imap_connect(&acc).await.unwrap();
    c.append("INBOX", None, original.as_bytes()).await.unwrap();
    c.logout().await.unwrap();
    svc.sync_account(acc.id).await.unwrap();

    let out = OutgoingMessage {
        to: vec![Address { name: Some("Pepe".into()), email: "pepe@example.org".into() }],
        bcc: vec![Address { name: None, email: "oculto@example.org".into() }],
        subject: format!("Re: Pregunta {tag}"),
        body_text: "Sí, allí estaré.".into(),
        in_reply_to: Some(format!("<orig{tag}@example.org>")),
        references: vec![format!("<orig{tag}@example.org>")],
        ..Default::default()
    };
    let report = svc.send_message(acc.id, &out).await.unwrap();
    assert!(report.saved_to_sent, "{report:?}");

    // El servidor SMTP lo recibió, con el BCC solo en el sobre.
    let mut found = false;
    for e in std::fs::read_dir(&outdir).unwrap() {
        let raw = std::fs::read_to_string(e.unwrap().path()).unwrap();
        if raw.contains(&format!("Re: Pregunta {tag}")) {
            found = true;
            assert!(raw.contains("X-Envelope-To: pepe@example.org,oculto@example.org"));
            let headers = raw.split("\r\n\r\n").nth(1).unwrap_or_default();
            assert!(!headers.contains("Bcc"));
            assert!(raw.contains(&format!("In-Reply-To: <orig{tag}@example.org>")));
        }
    }
    assert!(found, "el mensaje no llegó al servidor SMTP");

    // Copia en Enviados y original marcado como respondido.
    svc.sync_account(acc.id).await.unwrap();
    {
        let store = svc.store();
        let sent =
            store.folders(acc.id).unwrap().into_iter().find(|f| f.role == Some(FolderRole::Sent));
        let hits = store.search(&format!("Pregunta {tag}"), Some(acc.id), 10).unwrap();
        assert!(hits.iter().any(|m| Some(m.folder_id) == sent.as_ref().map(|f| f.id)));
        let orig = hits.iter().find(|m| m.subject == format!("Pregunta {tag}")).unwrap();
        assert!(orig.flags.answered);
    }

    // Contraseña SMTP incorrecta → error de autenticación.
    let bad = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    let a2 = bad
        .add_account(
            &NewAccount {
                auth: Default::default(),
                display_name: "Ana".into(),
                email: USER.into(),
                imap: server("RUSTLOOK_TEST_IMAP", Security::Tls).unwrap(),
                smtp: server("RUSTLOOK_TEST_SMTP", Security::Starttls).unwrap(),
            },
            "mala",
        )
        .await
        .unwrap();
    let err = bad.send_message(a2.id, &out).await.err().unwrap();
    assert!(matches!(err, rustlook_service::Error::Mail(rustlook_mail::Error::Auth)), "{err}");
}

#[tokio::test]
async fn send_requires_recipient() {
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let err = svc.send_message(1, &OutgoingMessage::default()).await.err().unwrap();
    assert!(matches!(err, rustlook_service::Error::Invalid(_)));
}
