// SPDX-License-Identifier: GPL-3.0-or-later
//! Replies and forwards of real messages, against `scripts/test-imap-server.sh`. Skipped if
//! `RUSTLOOK_TEST_IMAP` is missing.

use rustlook_core::{NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use rustlook_service::export::{ExportFormat, ExportSource};
use std::sync::Arc;

const USER: &str = "ana@example.com";

#[tokio::test]
async fn reply_to_and_forwarded_attachments() {
    let Ok(addr) = std::env::var("RUSTLOOK_TEST_IMAP") else {
        eprintln!("test server not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let server = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: USER.into(),
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    let mut new = NewAccount {
        auth: Default::default(),
        display_name: "Ana".into(),
        email: USER.into(),
        imap: server.clone(),
        smtp: server,
        jmap: None,
    };
    let acc = svc.add_account(&new, "secreto").await.unwrap();

    let subject = format!("Reenvio {}", std::process::id());
    let raw = format!(
        "From: Tienda <no-responder@example.org>\r\nReply-To: Ayuda <ayuda@example.org>\r\n\
         To: {USER}, bea@example.org\r\nCc: eva@example.org\r\nSubject: {subject}\r\n\
         Message-ID: <{}@example.org>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=M\r\n\r\n\
         --M\r\nContent-Type: multipart/related; boundary=R\r\n\r\n\
         --R\r\nContent-Type: text/html\r\n\r\n<p>Tu pedido <img src=\"cid:foto\"></p>\r\n\
         --R\r\nContent-Type: image/png\r\nContent-ID: <foto>\r\n\r\nPNG\r\n--R--\r\n\
         --M\r\nContent-Type: application/pdf\r\n\
         Content-Disposition: attachment; filename=\"factura.pdf\"\r\n\r\n%PDF\r\n--M--\r\n",
        std::process::id()
    );
    let mut c = svc.imap_connect(&acc).await.unwrap();
    c.append("INBOX", None, raw.as_bytes()).await.unwrap();
    c.logout().await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    let id = {
        let hits = svc.store().search(&subject, Some(acc.id), 10).unwrap();
        hits.iter().find(|m| m.subject == subject).unwrap().id
    };

    let emails = |l: &[rustlook_core::Address]| {
        l.iter().map(|a| a.email.clone()).collect::<Vec<_>>().join(" ")
    };
    let one = svc.prepare_reply(id, "hola", false, false).await.unwrap();
    assert!(one.reply_to_checked);
    assert_eq!(emails(&one.message.to), "ayuda@example.org");
    assert!(one.message.cc.is_empty());
    let all = svc.prepare_reply(id, "hola", true, false).await.unwrap().message;
    assert_eq!(emails(&all.to), "ayuda@example.org bea@example.org");
    assert_eq!(emails(&all.cc), "eva@example.org");

    let forward = svc.prepare_forward(id, false).await.unwrap();
    assert!(forward.body_text.contains("Tu pedido"), "{}", forward.body_text);
    assert!(forward.to.is_empty());
    assert_eq!(forward.attachments.len(), 2);
    assert!(forward.attachments.iter().all(|a| a.content_id.is_none()));
    let pdf =
        forward.attachments.iter().find(|a| a.filename.as_deref() == Some("factura.pdf")).unwrap();
    assert_eq!(pdf.data, b"%PDF");

    // With the formatting: the images shown in the quote are not attachments.
    let one_html = svc.prepare_reply(id, "hola", false, true).await.unwrap().message;
    assert_eq!(one_html.body_text, one.message.body_text);
    let html = one_html.body_html.unwrap();
    assert!(html.contains("<p>Tu pedido <img src=\"cid:foto\"></p>"), "{html}");
    assert_eq!(one_html.attachments.len(), 1);
    assert_eq!(one_html.attachments[0].content_id.as_deref(), Some("foto"));
    let forward = svc.prepare_forward(id, true).await.unwrap();
    assert!(forward.body_html.unwrap().contains("Tu pedido"));
    let ids: Vec<_> = forward.attachments.iter().map(|a| a.content_id.as_deref()).collect();
    assert_eq!((ids.len(), ids.contains(&Some("foto")), ids.contains(&None)), (2, true, true));

    // Without the local copy (attachments kept in S3), Reply-To is asked to the server.
    svc.store().drop_local_copies(id, false).unwrap();
    assert!(svc.store().message_raw(id).unwrap().is_none());
    assert_eq!(svc.prepare_reply(id, "hola", false, false).await.unwrap(), one);

    // The same for exporting it: exactly as it was received.
    let dir = tempfile::tempdir().unwrap();
    let source = ExportSource::Messages(vec![id]);
    let r = svc.export_mail(&source, ExportFormat::Eml, dir.path(), &|_| true).await.unwrap();
    assert_eq!((r.exported, r.failed), (1, 0), "{:?}", r.errors);
    let file = std::fs::read_dir(r.path.unwrap()).unwrap().next().unwrap().unwrap().path();
    assert_eq!(std::fs::read_to_string(file).unwrap(), raw);
    let saved = dir.path().join("uno.eml");
    svc.save_message(id, &saved).await.unwrap();
    assert_eq!(std::fs::read_to_string(saved).unwrap(), raw);

    // And without a connection, the draft is for the sender and says so.
    new.imap.port = 1;
    svc.update_account(acc.id, &new, None).await.unwrap();
    let offline = svc.prepare_reply(id, "hola", false, false).await.unwrap();
    assert!(!offline.reply_to_checked);
    assert_eq!(emails(&offline.message.to), "no-responder@example.org");
}
