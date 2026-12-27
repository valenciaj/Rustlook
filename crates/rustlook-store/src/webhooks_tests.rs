// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::{FeedMeta, NewFeedItem};
use chrono::Duration;
use rustlook_core::{
    Address, Flags, FolderRole, NewAccount, NewContact, NewEvent, NewMessage, NewTask, Security,
    ServerConfig, TaskStatus,
};
use serde_json::{Value, json};

fn account(s: &Store, email: &str) -> i64 {
    let server = ServerConfig {
        host: "mail.example.com".into(),
        port: 993,
        security: Security::Tls,
        username: "u".into(),
    };
    s.create_account(&NewAccount {
        auth: Default::default(),
        display_name: "Ana".into(),
        email: email.into(),
        imap: server.clone(),
        smtp: server,
        jmap: None,
    })
    .unwrap()
    .id
}

fn hook(events: &[&str], detail: WebhookDetail) -> NewWebhook {
    NewWebhook {
        name: "n8n".into(),
        url: "https://example.com/hook".into(),
        enabled: true,
        events: events.iter().map(|e| e.to_string()).collect(),
        accounts: None,
        detail,
    }
}

/// Every event there is.
fn all() -> Vec<&'static str> {
    rustlook_core::WEBHOOK_GROUPS.iter().flat_map(|(_, e)| e.iter().map(|(n, _)| *n)).collect()
}

/// Takes what is queued for a webhook.
fn take(s: &Store, id: i64) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    while let Some(d) = s.next_delivery(id, Utc::now() + Duration::seconds(1)).unwrap() {
        s.delete_delivery(d.id).unwrap();
        let v: Value = serde_json::from_str(&d.payload).unwrap();
        assert_eq!(v["type"], d.event);
        assert!(v["timestamp"].as_str().unwrap().parse::<DateTime<Utc>>().is_ok());
        out.push((d.event, v));
    }
    out
}

fn names(s: &Store, id: i64) -> Vec<String> {
    take(s, id).into_iter().map(|(n, _)| n).collect()
}

fn event(calendar_id: i64) -> NewEvent {
    NewEvent {
        calendar_id,
        uid: String::new(),
        summary: "Reunión \"A\\n\"".into(),
        description: "secreta".into(),
        location: "Sala 1".into(),
        start: "2027-01-10T09:00:00Z".parse().unwrap(),
        end: "2027-01-10T10:00:00Z".parse().unwrap(),
        all_day: false,
        rrule: None,
        reminder: Default::default(),
    }
}

fn message(uid: u32) -> NewMessage {
    NewMessage {
        uid,
        message_id: Some("<1@example.org>".into()),
        in_reply_to: None,
        references: vec![],
        subject: "Hola".into(),
        from: Some(Address { name: Some("Bea".into()), email: "bea@example.org".into() }),
        to: vec![Address { name: None, email: "ana@example.com".into() }],
        cc: vec![],
        date: "2026-12-01T00:00:00Z".parse().unwrap(),
        flags: Flags::default(),
        size: 10,
        body_text: Some("cuerpo".into()),
        body_html: None,
        raw: None,
        attachments: vec![],
        keywords: vec![],
    }
}

#[test]
fn items_created_changed_and_deleted() {
    let s = Store::open_in_memory().unwrap();
    let w = s.add_webhook(&hook(&all(), WebhookDetail::Full), "x", None).unwrap().id;
    let cal = s.calendars().unwrap()[0].id;
    let e = s.add_event(&event(cal)).unwrap();
    let got = take(&s, w);
    assert_eq!(got.len(), 1);
    let uid = &e.event.uid;
    assert_eq!(got[0].1["account"], Value::Null);
    assert_eq!(
        got[0].1["data"],
        json!({"id": e.id, "calendar_id": cal, "uid": uid, "summary": "Reunión \"A\\n\"",
            "start": "2027-01-10T09:00:00Z", "end": "2027-01-10T10:00:00Z", "all_day": false,
            "location": "Sala 1", "description": "secreta"})
    );
    // Saving without changes, or noting that it was uploaded, is not a change.
    s.update_event(e.id, &e.event).unwrap();
    let calendar = crate::DavCollection::Calendar;
    let sent = s.item_json(calendar, e.id).unwrap();
    s.mark_uploaded(calendar, cal, e.id, "/x", Some("1"), &sent).unwrap();
    assert!(names(&s, w).is_empty());
    s.update_event(e.id, &NewEvent { location: "Sala 2".into(), ..e.event.clone() }).unwrap();
    s.emit_reminder_webhook(e.id, e.event.start, e.event.end).unwrap();
    s.delete_event(e.id).unwrap();
    assert_eq!(names(&s, w), ["event.updated", "event.reminder", "event.deleted"]);

    let new = NewTask { calendar_id: cal, summary: "Pan".into(), ..Default::default() };
    let t = s.add_task(&new).unwrap();
    s.update_task(t.id, &NewTask { priority: 1, ..t.task.clone() }).unwrap();
    s.set_task_status(t.id, TaskStatus::Completed).unwrap();
    s.emit_task_due_webhook(t.id).unwrap();
    s.delete_task(t.id).unwrap();
    assert_eq!(
        names(&s, w),
        ["task.created", "task.updated", "task.completed", "task.due", "task.deleted"]
    );

    let c = NewContact {
        address_book_id: s.address_books().unwrap()[0].id,
        uid: String::new(),
        full_name: "Bea".into(),
        emails: vec!["bea@example.org".into(), "b\\n\"x@example.org".into()],
        ..Default::default()
    };
    let c = s.add_contact(&c).unwrap();
    let got = take(&s, w);
    assert_eq!(got[0].0, "contact.created");
    assert_eq!(got[0].1["data"]["emails"], json!(["bea@example.org", "b\\n\"x@example.org"]));
    assert_eq!(got[0].1["data"]["phones"], json!([]));
    s.update_contact(c.id, &NewContact { notes: "x".into(), ..c.contact.clone() }).unwrap();
    let friend =
        NewContact { categories: vec!["Amigos".into()], ..s.contact(c.id).unwrap().contact };
    s.update_contact(c.id, &friend).unwrap();
    s.delete_contact(c.id).unwrap();
    assert_eq!(names(&s, w), ["contact.updated", "contact.updated", "contact.deleted"]);

    // A whole calendar is not reported event by event.
    s.add_event(&event(cal)).unwrap();
    take(&s, w);
    s.delete_calendar(cal).unwrap();
    assert!(names(&s, w).is_empty());
}

#[test]
fn messages_by_level_of_detail() {
    let mut s = Store::open_in_memory().unwrap();
    let acc = account(&s, "ana@example.com");
    let inbox = s.upsert_folder(acc, "INBOX", "INBOX", Some(FolderRole::Inbox)).unwrap();
    let [low, mid, high] = WebhookDetail::ALL.map(|d| {
        s.add_webhook(&hook(&["mail.received", "mail.updated"], d), "x", None).unwrap().id
    });
    let id = s.upsert_message(inbox, &message(1)).unwrap();
    assert!(names(&s, low).is_empty(), "storing a message is not receiving it");
    s.emit_message_webhook("mail.received", id).unwrap();
    s.set_flags(id, Flags { seen: true, ..Default::default() }).unwrap();
    s.set_flags(id, Flags { seen: true, ..Default::default() }).unwrap();
    let got = take(&s, low);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].1["account"], json!({"kind": "mail", "id": acc}));
    let flags = json!({"seen": false, "flagged": false, "answered": false, "draft": false});
    assert_eq!(
        got[0].1["data"],
        json!({"id": id, "folder_id": inbox, "message_id": "<1@example.org>",
            "date": got[0].1["data"]["date"], "flags": flags})
    );
    assert_eq!(got[1].1["data"]["flags"]["seen"], true);

    let got = take(&s, mid);
    assert_eq!(got[0].1["account"]["email"], "ana@example.com");
    assert_eq!(got[0].1["data"]["from"], json!({"name": "Bea", "email": "bea@example.org"}));
    assert_eq!(got[0].1["data"]["to"], json!([{"name": null, "email": "ana@example.com"}]));
    assert_eq!(got[0].1["data"]["attachments"], json!([]));
    assert!(got[0].1["data"].get("text").is_none());
    let got = take(&s, high);
    assert_eq!(got[0].1["data"]["text"], "cuerpo");
    assert_eq!(got[1].1["data"]["subject"], "Hola");

    // Snoozed and back.
    let back =
        s.add_webhook(&hook(&["mail.returned"], WebhookDetail::Minimal), "x", None).unwrap().id;
    s.set_snoozed(id, Some(Utc::now() - Duration::minutes(1))).unwrap();
    assert!(names(&s, back).is_empty());
    s.wake_snoozed(Utc::now()).unwrap();
    assert_eq!(names(&s, back), ["mail.returned"]);
}

#[test]
fn only_the_chosen_accounts() {
    let s = Store::open_in_memory().unwrap();
    let (work, home) = (account(&s, "work@example.com"), account(&s, "home@example.com"));
    let dav = s.add_dav_account_for("Work", "https://dav", "u", Some(work)).unwrap().id;
    s.set_dav_last_sync(dav, Utc::now()).unwrap();
    let calendar = crate::dav::DavCollection::Calendar;
    let work_cal = s.ensure_dav_collection(calendar, dav, "/c", "Work", None).unwrap();
    let only = |mail: Vec<i64>, dav: Vec<i64>| NewWebhook {
        accounts: Some(WebhookAccounts { mail, dav }),
        ..hook(&all(), WebhookDetail::Summary)
    };
    let w = s.add_webhook(&only(vec![work], vec![]), "x", None).unwrap().id;
    let d = s.add_webhook(&only(vec![], vec![dav]), "x", None).unwrap().id;
    assert!(s.add_webhook(&only(vec![99], vec![]), "x", None).is_err());
    assert_eq!(s.webhooks().unwrap().len(), 2);

    // The local calendar and the other account are left out; the program itself is not.
    s.add_event(&event(s.calendars().unwrap()[0].id)).unwrap();
    s.add_event(&event(work_cal)).unwrap();
    for source in [WebhookSource::Mail(home), WebhookSource::Mail(work), WebhookSource::Dav(dav)] {
        s.emit_webhook("sync.failed", source, &WebhookData::default()).unwrap();
    }
    s.emit_webhook("app.started", WebhookSource::Local, &WebhookData::default()).unwrap();
    let got = take(&s, w);
    let types: Vec<_> = got.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(types, ["event.created", "sync.failed", "sync.failed", "app.started"]);
    assert_eq!(got[0].1["account"], json!({"kind": "dav", "id": dav, "name": "Work"}));
    assert_eq!(got[1].1["account"]["email"], "work@example.com");
    assert_eq!(names(&s, d), ["event.created", "sync.failed", "app.started"]);

    // Without its account, the webhook is not open to the others.
    s.delete_account(work).unwrap();
    assert_eq!(names(&s, w), ["account.removed"]);
    let after = s.webhook(w).unwrap().webhook.accounts;
    assert_eq!(after, Some(WebhookAccounts::default()));
    s.emit_webhook("sync.failed", WebhookSource::Mail(home), &WebhookData::default()).unwrap();
    account(&s, "new@example.com");
    assert!(names(&s, w).is_empty());
}

#[test]
fn what_was_already_there_is_not_news() {
    let s = Store::open_in_memory().unwrap();
    let w = s.add_webhook(&hook(&all(), WebhookDetail::Minimal), "x", None).unwrap().id;
    let dav = s.add_dav_account("Nube", "https://dav", "u").unwrap().id;
    let calendar = crate::dav::DavCollection::Calendar;
    let cal = s.ensure_dav_collection(calendar, dav, "/c", "Nube", None).unwrap();
    let remote = |uid: &str| NewEvent { uid: uid.into(), ..event(cal) };
    s.upsert_remote_event("/c/1", Some("1"), &remote("1")).unwrap();
    assert!(names(&s, w).is_empty());
    s.set_dav_last_sync(dav, Utc::now()).unwrap();
    s.upsert_remote_event("/c/1", Some("2"), &remote("1")).unwrap();
    s.upsert_remote_event("/c/2", Some("1"), &remote("2")).unwrap();
    assert_eq!(names(&s, w), ["event.created"]);

    let feed = s.add_feed("https://example.com/feed", "", None).unwrap().id;
    let item = |guid: &str| NewFeedItem {
        guid: guid.into(),
        title: "Título".into(),
        link: None,
        author: None,
        published: None,
        content: String::new(),
    };
    let meta = FeedMeta::default();
    let now = Utc::now();
    s.save_feed_fetch(feed, &meta, &[item("a"), item("b")], now).unwrap();
    assert!(names(&s, w).is_empty());
    s.save_feed_fetch(feed, &meta, &[item("b"), item("c")], now + Duration::minutes(5)).unwrap();
    assert_eq!(names(&s, w), ["news.received"]);
}

#[test]
fn the_queue() {
    let s = Store::open_in_memory().unwrap();
    let new = hook(&["app.started"], WebhookDetail::Summary);
    let w = s.add_webhook(&new, "x", None).unwrap().id;
    let emit = || {
        s.emit_webhook("app.started", WebhookSource::Local, &WebhookData::default()).unwrap();
    };
    emit();
    emit();
    let now = Utc::now() + Duration::seconds(1);
    assert_eq!(s.webhooks_due(now).unwrap(), [w]);
    let first = s.next_delivery(w, now).unwrap().unwrap();
    // The one that fails waits longer than the rest.
    let (next, rest) = (now + Duration::minutes(5), now + Duration::seconds(30));
    s.delay_delivery(w, first.id, next, rest).unwrap();
    assert!(s.webhooks_due(now).unwrap().is_empty());
    let soon = s.next_webhook_after(now).unwrap().unwrap();
    assert_eq!(soon.timestamp_millis(), rest.timestamp_millis());
    assert_ne!(s.next_delivery(w, rest).unwrap().unwrap().id, first.id);
    assert_eq!(s.webhook(w).unwrap().pending, 2);

    // With another address it is tried right away; asking for less, it is discarded.
    let moved = NewWebhook { url: "https://example.org".into(), ..new.clone() };
    s.update_webhook(w, &moved, None).unwrap();
    assert_eq!(s.next_delivery(w, now).unwrap().unwrap().attempts, 1);
    let less = NewWebhook { detail: WebhookDetail::Minimal, ..moved.clone() };
    assert_eq!(s.update_webhook(w, &less, None).unwrap().pending, 0);
    emit();
    let off = NewWebhook { enabled: false, ..less.clone() };
    assert_eq!(s.update_webhook(w, &off, None).unwrap().pending, 0);
    emit();
    assert_eq!(s.webhook(w).unwrap().pending, 0);

    s.update_webhook(w, &less, None).unwrap();
    emit();
    assert_eq!(s.purge_deliveries(Utc::now() - Duration::days(3)).unwrap(), 0);
    assert_eq!(s.purge_deliveries(now).unwrap(), 1);
    emit();
    s.delete_webhook(w).unwrap();
    assert!(s.webhooks_due(now).unwrap().is_empty());
    assert!(matches!(s.delete_webhook(w), Err(Error::NotFound)));
}
