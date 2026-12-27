// SPDX-License-Identifier: GPL-3.0-or-later
//! Invitations with real servers (see `smtp_send.rs`): skipped if `RUSTLOOK_TEST_SMTP` or
//! `RUSTLOOK_TEST_IMAP` are missing.

use chrono::{Duration, TimeZone, Utc};
use rustlook_core::{
    Address, Attendance, InvitationMethod, InvitationState, NewAccount, NewEvent, Security,
    ServerConfig,
};
use rustlook_dav::itip;
use rustlook_mail::invite::find_calendar;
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

fn addr(email: &str) -> Address {
    Address { name: None, email: email.into() }
}

/// Invitations that reached the SMTP server about `summary`: (recipients, contents), in order.
fn sent(summary: &str) -> Vec<(String, rustlook_core::Invitation)> {
    let dir = std::env::var("RUSTLOOK_SMTP_DIR").unwrap_or("/tmp/rustlook-smtp".into());
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    files
        .iter()
        .filter_map(|p| {
            let raw = std::fs::read(p).unwrap();
            let i = itip::parse(&find_calendar(&raw)?)?;
            let text = String::from_utf8_lossy(&raw).into_owned();
            let to = text.lines().find_map(|l| l.strip_prefix("X-Envelope-To: "))?.to_string();
            (i.summary == summary).then_some((to, i))
        })
        .collect()
}

#[tokio::test]
async fn invite_and_answer() {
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
    let new = NewAccount {
        display_name: "Ana".into(),
        email: USER.into(),
        imap,
        smtp,
        auth: Default::default(),
        jmap: None,
    };
    let acc = svc.add_account(&new, "secreto").await.unwrap();
    let tag = std::process::id();

    // ---------- Inviting ----------
    let summary = format!("Diseño {tag}");
    let cal = svc.store().calendars().unwrap()[0].id;
    let start = Utc.with_ymd_and_hms(2027, 1, 14, 9, 0, 0).unwrap();
    let mut event = NewEvent {
        calendar_id: cal,
        uid: String::new(),
        summary: summary.clone(),
        description: String::new(),
        location: "Sala 2".into(),
        start,
        end: start + Duration::hours(1),
        all_day: false,
        rrule: None,
        reminder: Default::default(),
    };
    let id = svc.store().add_event(&event).unwrap().id;
    let (bea, luis, eva) =
        (addr("bea@example.org"), addr("luis@example.org"), addr("eva@example.org"));
    let both = [bea.clone(), luis.clone(), addr(USER)];
    let m = svc.invite(id, acc.id, &both).await.unwrap().unwrap();
    assert_eq!((m.guests.len(), m.sequence), (2, 0), "the organizer is not a guest");
    let s = sent(&summary);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].0, "bea@example.org,luis@example.org");
    assert_eq!((s[0].1.method, s[0].1.start), (InvitationMethod::Request, start));
    assert_eq!(s[0].1.organizer.as_ref().unwrap().email, USER);

    // Nothing changed: nobody is bothered.
    svc.invite(id, acc.id, &both).await.unwrap();
    assert_eq!(sent(&summary).len(), 1);
    svc.store().set_guest_status(id, &bea.email, Attendance::Accepted, Utc::now()).unwrap();

    // Eva joins and Luis is left out: only they are told.
    let m = svc.invite(id, acc.id, &[bea.clone(), eva.clone()]).await.unwrap().unwrap();
    assert_eq!((m.guests[0].status, m.sequence), (Attendance::Accepted, 0));
    let s = sent(&summary);
    assert_eq!(s.len(), 3);
    assert_eq!((s[1].0.as_str(), s[1].1.method), ("luis@example.org", InvitationMethod::Cancel));
    assert_eq!((s[2].0.as_str(), s[2].1.method), ("eva@example.org", InvitationMethod::Request));

    // New time: everyone, and they must answer again.
    event.start += Duration::hours(2);
    event.end += Duration::hours(2);
    svc.store().update_event(id, &event).unwrap();
    let m = svc.invite(id, acc.id, &[bea, eva]).await.unwrap().unwrap();
    assert_eq!((m.guests[0].status, m.sequence), (Attendance::NeedsAction, 1));
    assert_eq!(sent(&summary)[3].0, "bea@example.org,eva@example.org");
    svc.cancel_meeting(id).await.unwrap();
    let s = sent(&summary);
    assert_eq!((s.len(), s[4].1.method, s[4].1.sequence), (5, InvitationMethod::Cancel, 2));
    assert!(svc.store().meeting(id).unwrap().is_none());
    svc.store().event(id).unwrap();

    // ---------- Answering ----------
    let summary = format!("Plan {tag}");
    let ics = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:p{tag}@x\r\n\
         DTSTAMP:20261201T080000Z\r\nDTSTART:20270115T090000Z\r\nDTEND:20270115T100000Z\r\n\
         SUMMARY:{summary}\r\nORGANIZER;CN=Pepe:mailto:pepe@example.org\r\n\
         ATTENDEE;RSVP=TRUE:mailto:Ana@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let raw = format!(
        "From: Pepe <pepe@example.org>\r\nTo: {USER}\r\nSubject: {summary}\r\n\
         Message-ID: <inv{tag}@example.org>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/alternative; boundary=B\r\n\r\n--B\r\n\
         Content-Type: text/plain\r\n\r\nPlan\r\n--B\r\n\
         Content-Type: text/calendar; method=REQUEST; charset=utf-8\r\n\r\n{ics}--B--\r\n"
    );
    let mut c = svc.imap_connect(&acc).await.unwrap();
    c.append("INBOX", None, raw.as_bytes()).await.unwrap();
    c.logout().await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    let find = || {
        let hits = svc.store().search(&summary, Some(acc.id), 10).unwrap();
        hits.into_iter().find(|m| m.subject == summary).unwrap()
    };
    let msg = find().id;

    let r = svc.answer_invitation(msg, Attendance::Accepted, None).await.unwrap();
    let event = r.event_id.unwrap();
    assert_eq!(svc.store().event(event).unwrap().event.uid, format!("p{tag}@x"));
    let s = sent(&summary);
    assert_eq!((s[0].0.as_str(), s[0].1.method), ("pepe@example.org", InvitationMethod::Reply));
    assert_eq!(s[0].1.guests[0].status, Attendance::Accepted);
    assert_eq!(s[0].1.guests[0].address.email, "Ana@example.com", "as invited");
    assert!(find().flags.answered);
    let seen = svc.invitation(msg).unwrap().unwrap();
    assert_eq!((seen.state, seen.response), (InvitationState::Open, Some(Attendance::Accepted)));

    // Changing one's mind does not duplicate the event; declining removes it.
    let r = svc.answer_invitation(msg, Attendance::Tentative, None).await.unwrap();
    assert_eq!(r.event_id, Some(event));
    let r = svc.answer_invitation(msg, Attendance::Declined, None).await.unwrap();
    assert_eq!(r.event_id, None);
    assert!(svc.store().event(event).is_err());
    assert_eq!(sent(&summary)[2].1.guests[0].status, Attendance::Declined);
}
