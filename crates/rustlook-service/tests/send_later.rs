// SPDX-License-Identifier: GPL-3.0-or-later
//! Real scheduled send with a follow-up that closes when the reply arrives. Same servers as
//! `smtp_send.rs`; skipped if `RUSTLOOK_TEST_SMTP` or `RUSTLOOK_TEST_IMAP` are missing.

use chrono::{Duration, Utc};
use rustlook_core::{
    Address, FollowUpStatus, NewAccount, NewScheduled, OutgoingMessage, Security, ServerConfig,
};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

const USER: &str = "ana@example.com";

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
async fn scheduled_send_and_follow_up_closed_by_reply() {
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
            "secreto",
        )
        .await
        .unwrap();
    svc.sync_account(acc.id).await.unwrap();

    let tag = format!("{}-{}", std::process::id(), Utc::now().timestamp_millis());
    let out = OutgoingMessage {
        to: vec![Address { name: Some("Pepe".into()), email: "pepe@example.org".into() }],
        subject: format!("Programado {tag}"),
        body_text: "Sale más tarde.".into(),
        ..Default::default()
    };
    let later = NewScheduled {
        send_at: Utc::now() + Duration::hours(2),
        message: out.clone(),
        follow_up_days: Some(3),
    };
    let s = svc.schedule_message(acc.id, &later).await.unwrap();
    assert!(svc.send_due_scheduled().await.unwrap().is_empty(), "it is not time yet");

    // The time comes.
    svc.reschedule(s.id, Utc::now() - Duration::seconds(1)).unwrap();
    let sent = svc.send_due_scheduled().await.unwrap();
    assert_eq!(sent.len(), 1);
    let report = sent[0].result.clone().unwrap();
    assert!(report.saved_to_sent);
    assert!(svc.scheduled_messages().unwrap().is_empty());
    let found = std::fs::read_dir(&outdir)
        .unwrap()
        .any(|e| std::fs::read_to_string(e.unwrap().path()).unwrap_or_default().contains(&tag));
    assert!(found, "the message did not reach the SMTP server");

    // An open follow-up remains with its Message-ID.
    let mid = report.message_id.unwrap();
    let open = svc.follow_ups(true).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(
        (open[0].message_id.as_str(), open[0].status),
        (mid.as_str(), FollowUpStatus::Waiting)
    );

    // Pepe replies: on sync, the follow-up closes by itself.
    let reply = format!(
        "From: Pepe <pepe@example.org>\r\nTo: {USER}\r\nSubject: Re: Programado {tag}\r\n\
         Message-ID: <re{tag}@example.org>\r\nIn-Reply-To: {mid}\r\n\r\nRecibido.\r\n"
    );
    let mut c = svc.imap_connect(&acc).await.unwrap();
    c.append("INBOX", None, reply.as_bytes()).await.unwrap();
    c.logout().await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert!(svc.check_follow_ups().await.unwrap().is_empty());
    assert!(svc.follow_ups(true).unwrap().is_empty());
    let all = svc.follow_ups(false).unwrap();
    assert_eq!(all[0].status, FollowUpStatus::Replied);
}
