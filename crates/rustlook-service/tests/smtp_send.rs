// SPDX-License-Identifier: GPL-3.0-or-later
//! Real send: SMTP from `scripts/test-smtp-server.py` + IMAP from
//! `scripts/test-imap-server.sh`. Skipped if `RUSTLOOK_TEST_SMTP` (STARTTLS, e.g.
//! 127.0.0.1:1587) or `RUSTLOOK_TEST_IMAP` are missing.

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
        eprintln!("test servers not set: test skipped");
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
                jmap: None,
            },
            PASS,
        )
        .await
        .unwrap();

    // A message in INBOX to reply to.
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

    // The SMTP server received it, with the Bcc only in the envelope.
    let mut found = false;
    for e in std::fs::read_dir(&outdir).unwrap() {
        let raw = std::fs::read_to_string(e.unwrap().path()).unwrap();
        if raw.contains(&format!("Re: Pregunta {tag}")) {
            found = true;
            assert!(raw.contains("X-Envelope-To: pepe@example.org,oculto@example.org"));
            let headers = raw.split("\r\n\r\n").next().unwrap_or_default();
            assert!(!headers.contains("Bcc"));
            assert!(raw.contains(&format!("In-Reply-To: <orig{tag}@example.org>")));
            assert!(headers.contains("User-Agent: Rustlook/"));
        }
    }
    assert!(found, "the message did not reach the SMTP server");

    // With the setting off, nothing identifies the program.
    let mut settings = svc.settings();
    settings.compose.user_agent = false;
    svc.set_settings(&settings);
    let quiet = OutgoingMessage { subject: format!("Discreto {tag}"), ..out.clone() };
    svc.send_message(acc.id, &quiet).await.unwrap();
    let raw = std::fs::read_dir(&outdir)
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .find(|raw| raw.contains(&format!("Discreto {tag}")))
        .expect("the message did not reach the SMTP server");
    assert!(!raw.contains("User-Agent"));

    // From an alias, in the header and in the envelope; from someone else's address, refused.
    let ventas = Address { name: Some("Ventas".into()), email: "ventas@example.com".into() };
    svc.store().set_aliases(acc.id, std::slice::from_ref(&ventas)).unwrap();
    let mut alias = OutgoingMessage { subject: format!("Alias {tag}"), ..out.clone() };
    alias.from = Some("Ventas@example.com".into());
    svc.send_message(acc.id, &alias).await.unwrap();
    let raw = std::fs::read_dir(&outdir)
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .find(|raw| raw.contains(&format!("Alias {tag}")))
        .expect("the message did not reach the SMTP server");
    assert!(raw.contains("X-Envelope-From: ventas@example.com"), "{raw}");
    assert!(raw.contains("From: Ventas <ventas@example.com>"), "{raw}");
    alias.from = Some("jefe@example.com".into());
    let err = svc.send_message(acc.id, &alias).await.err().unwrap();
    assert!(matches!(err, rustlook_service::Error::Invalid(_)), "{err}");

    // Copy in Sent and original marked as answered.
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

    // Wrong SMTP password → authentication error.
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
                jmap: None,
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
