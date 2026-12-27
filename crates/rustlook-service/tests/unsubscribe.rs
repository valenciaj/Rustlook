// SPDX-License-Identifier: GPL-3.0-or-later
//! Unsubscribing by email, with the servers of `scripts/test-smtp-server.py` and
//! `scripts/test-imap-server.sh`. Skipped if `RUSTLOOK_TEST_SMTP` or `RUSTLOOK_TEST_IMAP` are
//! missing.

use rustlook_core::{NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::{Service, unsubscribe::Unsubscribe};
use std::sync::Arc;

const USER: &str = "ana@example.com";

fn server(var: &str, security: Security) -> Option<ServerConfig> {
    let addr = std::env::var(var).ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    let port = port.parse().ok()?;
    Some(ServerConfig { host: host.into(), port, security, username: USER.into() })
}

#[tokio::test]
async fn unsubscribes_by_email() {
    let (Some(imap), Some(smtp)) = (
        server("RUSTLOOK_TEST_IMAP", Security::Tls),
        server("RUSTLOOK_TEST_SMTP", Security::Starttls),
    ) else {
        eprintln!("test servers not set: test skipped");
        return;
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    let account = NewAccount {
        display_name: "Ana".into(),
        email: USER.into(),
        imap,
        smtp,
        auth: Default::default(),
        jmap: None,
    };
    let acc = svc.add_account(&account, "secreto").await.unwrap();

    // Subscribed with an alias: the request must go out from it.
    let alias = rustlook_core::Address { name: None, email: "boletines@example.com".into() };
    svc.store().set_aliases(acc.id, std::slice::from_ref(&alias)).unwrap();

    let tag = std::process::id();
    let newsletter = format!(
        "From: Boletín <boletin@example.org>\r\nTo: {}\r\nSubject: Novedades {tag}\r\n\
         List-Unsubscribe: <https://example.org/baja>,\r\n\
         \t<mailto:baja+{tag}@example.org?subject=Baja%20{tag}>\r\n\r\nHola\r\n",
        alias.email
    );
    let mut c = svc.imap_connect(&acc).await.unwrap();
    c.append("INBOX", None, newsletter.as_bytes()).await.unwrap();
    c.logout().await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    let id = svc.store().search(&format!("Novedades {tag}"), Some(acc.id), 1).unwrap().remove(0).id;

    let done = svc.unsubscribe(id).await.unwrap();
    let to = format!("baja+{tag}@example.org");
    assert!(matches!(&done, Unsubscribe::Email { to: t, .. } if *t == to), "{done:?}");
    let outdir = std::env::var("RUSTLOOK_SMTP_DIR").unwrap_or("/tmp/rustlook-smtp".into());
    let received = std::fs::read_dir(outdir)
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .find(|raw| raw.contains(&format!("X-Envelope-To: {to}")))
        .expect("the message did not reach the SMTP server");
    assert!(received.contains(&format!("Subject: Baja {tag}")));
    let from = received.lines().find(|l| l.starts_with("From: ")).unwrap();
    assert!(from.contains(&alias.email), "{from}");
}
