// SPDX-License-Identifier: GPL-3.0-or-later
//! Respuesta automática con los servidores de prueba IMAP y SMTP.
//! Se salta si faltan `RUSTLOOK_TEST_IMAP` o `RUSTLOOK_TEST_SMTP`.

use rustlook_core::{AutoReply, NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

fn server(var: &str, security: Security) -> Option<ServerConfig> {
    let addr = std::env::var(var).ok()?;
    let (host, port) = addr.rsplit_once(':')?;
    Some(ServerConfig {
        host: host.into(),
        port: port.parse().ok()?,
        security,
        username: "ana@example.com".into(),
    })
}

#[tokio::test]
async fn replies_once_and_skips_lists() {
    let (Some(imap), Some(smtp)) = (
        server("RUSTLOOK_TEST_IMAP", Security::Tls),
        server("RUSTLOOK_TEST_SMTP", Security::Starttls),
    ) else {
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
                email: "ana@example.com".into(),
                imap,
                smtp,
                auth: Default::default(),
            },
            "secreto",
        )
        .await
        .unwrap();
    svc.sync_account(acc.id).await.unwrap();
    let tag = format!("AR{}", std::process::id());
    svc.store()
        .set_autoreply(
            acc.id,
            &AutoReply {
                enabled: true,
                subject: format!("Fuera de la oficina {tag}"),
                body: "Vuelvo el lunes.".into(),
                until: None,
            },
        )
        .unwrap();

    let sender = format!("cliente{tag}@example.org");
    let mails = [
        format!(
            "From: Cliente <{sender}>\r\nTo: ana@example.com\r\nSubject: Hola {tag}\r\n\r\nx\r\n"
        ),
        format!(
            "From: Lista <lista{tag}@example.org>\r\nTo: ana@example.com\r\n\
             List-Id: <lista.example.org>\r\nSubject: Boletín {tag}\r\n\r\nx\r\n"
        ),
        format!(
            "From: Otro <otro{tag}@example.org>\r\nTo: equipo@example.com\r\nSubject: CCO {tag}\r\n\r\nx\r\n"
        ),
    ];
    let append_all = |mails: Vec<String>| {
        let svc = &svc;
        let account = svc.store().account(acc.id).unwrap();
        async move {
            let mut c = svc.imap_connect(&account).await.unwrap();
            for m in mails {
                c.append("INBOX", None, m.as_bytes()).await.unwrap();
            }
            let _ = c.logout().await;
        }
    };
    append_all(mails.to_vec()).await;
    let r = svc.sync_account(acc.id).await.unwrap();
    assert_eq!(r.auto_replies, 1, "{r:?}");

    // El mismo remitente otra vez: no se repite.
    append_all(vec![mails[0].replace("Hola", "Otra vez")]).await;
    let r = svc.sync_account(acc.id).await.unwrap();
    assert_eq!(r.auto_replies, 0, "{r:?}");

    let sent: Vec<String> = std::fs::read_dir(&outdir)
        .unwrap()
        .filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok())
        .filter(|t| t.contains(&format!("Fuera de la oficina {tag}")))
        .collect();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("Auto-Submitted: auto-replied"));
    assert!(sent[0].contains(&sender));

    svc.store().set_autoreply(acc.id, &AutoReply::default()).unwrap();
}
