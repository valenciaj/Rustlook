// SPDX-License-Identifier: GPL-3.0-or-later
//! What is done with an invitation, without a mail server. Sending is in
//! `tests/invitations.rs`.

use super::*;
use chrono::{Duration, TimeZone};
use rustlook_core::{FolderRole, NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use std::sync::Arc;

const ANA: &str = "ana@example.com";
const BEA: &str = "bea@example.org";

async fn ana() -> (Service, i64) {
    let s = ServerConfig {
        host: "mail.example.com".into(),
        port: 993,
        security: Security::Tls,
        username: ANA.into(),
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let new = NewAccount {
        auth: Default::default(),
        display_name: "Ana".into(),
        email: ANA.into(),
        imap: s.clone(),
        smtp: s,
        jmap: None,
    };
    let id = svc.add_account(&new, "pw").await.unwrap().id;
    (svc, id)
}

fn addr(email: &str) -> Address {
    Address { name: None, email: email.into() }
}

fn at(h: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 18, h, 0, 0).unwrap()
}

fn invitation(method: InvitationMethod, sequence: i64) -> Invitation {
    Invitation {
        method,
        uid: "m1@example.org".into(),
        sequence,
        stamp: at(1) + Duration::minutes(sequence),
        organizer: Some(addr(BEA)),
        guests: vec![Guest { address: addr(ANA), status: Attendance::NeedsAction }],
        summary: "Plan".into(),
        description: String::new(),
        location: String::new(),
        start: at(9),
        end: at(10),
        all_day: false,
        rrule: None,
        recurrence_id: None,
    }
}

/// Delivers the invitation as the sync does.
fn deliver(svc: &Service, account: i64, from: &str, i: &Invitation) -> i64 {
    let out = OutgoingMessage { to: vec![addr(ANA)], subject: "Plan".into(), ..Default::default() };
    let raw =
        invite::build(&addr(from), &out, i.method, &itip::to_ics(i, "UTC")).unwrap().formatted();
    let (id, m) = {
        let mut store = svc.store();
        let inbox =
            store.upsert_folder(account, "INBOX", "Entrada", Some(FolderRole::Inbox)).unwrap();
        let n = store.messages(inbox, 1000, 0).unwrap().len() as u32 + 1;
        let m = rustlook_mail::parse::parse_message(n, Default::default(), 0, None, &raw);
        (store.upsert_message(inbox, &m).unwrap(), m)
    };
    svc.record_answers(account, &[(id, m)]);
    id
}

fn accept(svc: &Service, account: i64, i: &Invitation) -> i64 {
    let store = svc.store();
    let cal = store.calendars().unwrap()[0].id;
    let event_id = store.add_event(&event_from(cal, i)).unwrap().id;
    let record = InvitationRecord {
        organizer: BEA.into(),
        sequence: i.sequence,
        stamp: i.stamp,
        response: Some(Attendance::Accepted),
        cancelled: false,
        event_id: Some(event_id),
    };
    store.save_invitation(account, &i.uid, None, &record).unwrap();
    event_id
}

#[tokio::test]
async fn versions_and_cancellation() {
    let (svc, acc) = ana().await;
    let first = invitation(InvitationMethod::Request, 0);
    let a = deliver(&svc, acc, BEA, &first);
    let r = svc.invitation(a).unwrap().unwrap();
    assert_eq!((r.state, r.response, r.event_id), (InvitationState::Open, None, None));

    let event = accept(&svc, acc, &first);
    let r = svc.invitation(a).unwrap().unwrap();
    assert_eq!((r.response, r.event_id), (Some(Attendance::Accepted), Some(event)));
    assert_eq!(svc.store().event_organizer(event).unwrap().as_deref(), Some(BEA));
    // Whoever is only a guest cannot invite others in the organizer's name.
    assert!(matches!(
        svc.invite(event, acc, &[addr("x@example.org")]).await,
        Err(Error::Action(_))
    ));

    // It changes: it must be answered again.
    let b = deliver(&svc, acc, BEA, &invitation(InvitationMethod::Request, 1));
    let r = svc.invitation(b).unwrap().unwrap();
    assert_eq!((r.state, r.response, r.changed), (InvitationState::Open, None, true));

    // A stranger cannot cancel it, whether or not they pass themselves off in the content.
    let cancel = invitation(InvitationMethod::Cancel, 2);
    deliver(&svc, acc, "eva@example.net", &cancel);
    let forged = Invitation { organizer: Some(addr("eva@example.net")), ..cancel.clone() };
    let f = deliver(&svc, acc, "eva@example.net", &forged);
    assert_eq!(svc.invitation(b).unwrap().unwrap().state, InvitationState::Open);
    assert!(svc.remove_cancelled(f).is_err());

    // A single day is cancelled: the event stays.
    let day = Invitation { recurrence_id: Some(at(9)), ..cancel.clone() };
    let d = deliver(&svc, acc, BEA, &day);
    assert_eq!(svc.invitation(d).unwrap().unwrap().state, InvitationState::Cancelled);
    assert!(svc.remove_cancelled(d).is_err());

    let c = deliver(&svc, acc, BEA, &cancel);
    assert_eq!(svc.invitation(b).unwrap().unwrap().state, InvitationState::Cancelled);
    assert!(svc.answer_invitation(b, Attendance::Accepted, None).await.is_err());
    svc.remove_cancelled(c).unwrap();
    assert!(svc.store().event(event).is_err());
    assert_eq!(svc.invitation(c).unwrap().unwrap().event_id, None);

    // Invited again.
    let e = deliver(&svc, acc, BEA, &invitation(InvitationMethod::Request, 3));
    assert_eq!(svc.invitation(e).unwrap().unwrap().state, InvitationState::Open);
}

#[tokio::test]
async fn answers_from_guests() {
    let (svc, acc) = ana().await;
    let own = Invitation {
        organizer: Some(addr(ANA)),
        guests: vec![],
        ..invitation(InvitationMethod::Request, 1)
    };
    let event = {
        let store = svc.store();
        let cal = store.calendars().unwrap()[0].id;
        let id = store.add_event(&event_from(cal, &own)).unwrap().id;
        let guests = [BEA, "luis@example.org"]
            .map(|e| Guest { address: addr(e), status: Attendance::NeedsAction });
        let m = Meeting {
            event_id: id,
            account_id: acc,
            uid: own.uid.clone(),
            sequence: 1,
            guests: guests.to_vec(),
        };
        store.save_meeting(&m, ("", "")).unwrap();
        id
    };
    let status = || svc.store().meeting(event).unwrap().unwrap().guests[0].status;
    let answer = |status, sequence, minute| Invitation {
        method: InvitationMethod::Reply,
        guests: vec![Guest { address: addr("BEA@example.org"), status }],
        stamp: at(2) + Duration::minutes(minute),
        sequence,
        ..own.clone()
    };

    let id = deliver(&svc, acc, BEA, &answer(Attendance::Accepted, 1, 5));
    assert_eq!(status(), Attendance::Accepted);
    let r = svc.invitation(id).unwrap().unwrap();
    assert_eq!((r.state, r.event_id), (InvitationState::Answer, Some(event)));
    // Not counted: written earlier, to a previous date, or by someone else.
    deliver(&svc, acc, BEA, &answer(Attendance::Tentative, 1, 1));
    deliver(&svc, acc, BEA, &answer(Attendance::Tentative, 0, 9));
    deliver(&svc, acc, "eva@example.net", &answer(Attendance::Tentative, 1, 9));
    assert_eq!(status(), Attendance::Accepted);
    deliver(&svc, acc, BEA, &answer(Attendance::Declined, 1, 9));
    assert_eq!(status(), Attendance::Declined);

    // Someone who reuses the UID cannot touch the meeting.
    let c = deliver(&svc, acc, "eva@example.net", &invitation(InvitationMethod::Cancel, 5));
    assert_eq!(svc.invitation(c).unwrap().unwrap().event_id, None);
    assert!(svc.remove_cancelled(c).is_err());
    // The copy of one's own invitation is not answered.
    let s = deliver(&svc, acc, ANA, &own);
    assert_eq!(svc.invitation(s).unwrap().unwrap().state, InvitationState::Own);
}

#[tokio::test]
async fn aliases_are_ours() {
    let (svc, account) = ana().await;
    svc.store().set_aliases(account, &[addr("ventas@example.com")]).unwrap();
    let acc = svc.store().account(account).unwrap();
    assert_eq!(svc.own_addresses().unwrap(), [ANA, "ventas@example.com"]);

    // The answer goes out from the address that was invited.
    let mut i = invitation(InvitationMethod::Request, 0);
    i.guests = vec![Guest { address: addr("Ventas@example.com"), status: Attendance::NeedsAction }];
    assert_eq!(svc.invited_as(&acc, &i).unwrap(), "Ventas@example.com");
    let sender = svc.sender(&acc, Some("Ventas@example.com")).unwrap();
    assert_eq!(sender.email, "ventas@example.com");

    // A meeting organized from an alias is our own.
    i.organizer = Some(addr("ventas@example.com"));
    assert_eq!(svc.known(&acc, i).unwrap().state, InvitationState::Own);
}
