// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use rustlook_core::{NewAccount, NewNotificationRule, NewTask, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use std::sync::Arc;

struct Mailbox {
    svc: Service,
    account: i64,
    inbox: i64,
    invoices: i64,
    junk: i64,
}

fn mailbox() -> Mailbox {
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let server = ServerConfig {
        host: "mail.example.com".into(),
        port: 993,
        security: Security::Tls,
        username: "ana".into(),
    };
    let new = NewAccount {
        auth: Default::default(),
        display_name: "Ana".into(),
        email: "ana@example.com".into(),
        imap: server.clone(),
        smtp: server,
        jmap: None,
    };
    let account = svc.store().create_account(&new).unwrap().id;
    let folder = |path: &str, role| svc.store().upsert_folder(account, path, path, role).unwrap();
    let inbox = folder("INBOX", Some(FolderRole::Inbox));
    let invoices = folder("Facturas", None);
    let junk = folder("Junk", Some(FolderRole::Junk));
    Mailbox { svc, account, inbox, invoices, junk }
}

impl Mailbox {
    fn store(&self, folder: i64, id: &str, headers: &str) -> (i64, NewMessage) {
        let raw = format!(
            "From: Marta Vidal <marta@example.com>\r\nMessage-ID: <{id}@x>\r\nSubject: {id}\r\n\
             {headers}\r\nHola\r\n"
        );
        let uid = self.svc.store().messages(folder, 100, 0).unwrap().len() as u32 + 1;
        let m =
            rustlook_mail::parse::parse_message(uid, Default::default(), 1, None, raw.as_bytes());
        (self.svc.store().upsert_message(folder, &m).unwrap(), m)
    }

    /// Subjects to notify about (`!`: urgent) after receiving those messages.
    fn receive(&self, list: &[(i64, &str, &str)]) -> Vec<String> {
        let mut arrivals = Arrivals::default();
        for (folder, id, headers) in list {
            let (id, m) = self.store(*folder, id, headers);
            arrivals.add(id, *folder, &m, true);
        }
        self.notices(arrivals)
    }

    fn notices(&self, arrivals: Arrivals) -> Vec<String> {
        let notices = self.svc.mail_notices(self.account, arrivals).unwrap();
        let mut v: Vec<String> = notices
            .into_iter()
            .map(|n| format!("{}{}", n.subject, if n.urgent { "!" } else { "" }))
            .collect();
        v.sort();
        v
    }

    fn rule(&self, r: NewNotificationRule) {
        self.svc.store().add_notification_rule(&r).unwrap();
    }

    fn switch(&self, on: bool) {
        let mut c = self.svc.settings();
        c.notifications.enabled = on;
        self.svc.set_settings(&c);
    }
}

#[test]
fn without_rules() {
    let b = mailbox();
    assert_eq!(
        b.receive(&[(b.inbox, "a", ""), (b.invoices, "b", ""), (b.junk, "c", "")]),
        ["a", "b"]
    );
    b.switch(false);
    assert!(b.receive(&[(b.inbox, "d", "")]).is_empty());
}

#[test]
fn rules_by_folder_priority_and_sender() {
    use NotificationAction::*;
    let b = mailbox();
    b.rule(NewNotificationRule {
        action: Urgent,
        priority: Some(Priority::High),
        ..Default::default()
    });
    b.rule(NewNotificationRule { action: Mute, folder_id: Some(b.invoices), ..Default::default() });
    b.rule(NewNotificationRule { folder_id: Some(b.junk), ..Default::default() });
    let list = [
        (b.inbox, "a", "X-Priority: 1\r\n"),
        (b.inbox, "b", ""),
        (b.invoices, "c", ""),
        (b.junk, "d", ""),
        // Only a rule that names Junk counts there.
        (b.junk, "e", "Importance: high\r\n"),
    ];
    assert_eq!(b.receive(&list), ["a!", "b", "d", "e"]);

    // With the switch off, only the exceptions.
    b.switch(false);
    b.rule(NewNotificationRule { sender: "MARTA@".into(), ..Default::default() });
    assert_eq!(b.receive(&[(b.inbox, "f", ""), (b.invoices, "g", "")]), ["f"]);
}

#[test]
fn each_message_once() {
    let b = mailbox();
    // As in Gmail: one message, in the inbox and in a label.
    assert_eq!(b.receive(&[(b.inbox, "a", ""), (b.invoices, "a", "")]), ["a"]);
    // It was already here: someone has copied it.
    let (id, _) = b.store(b.inbox, "b", "");
    assert!(b.receive(&[(b.invoices, "b", "")]).is_empty());
    // Moved from another program during this same sync.
    b.svc.store().delete_message(id).unwrap();
    let mut arrivals = Arrivals::default();
    let (id, m) = b.store(b.invoices, "c", "");
    arrivals.gone(Some("<c@x>".into()));
    arrivals.add(id, b.invoices, &m, true);
    assert!(b.notices(arrivals).is_empty());
    // Moved by the user.
    let (id, _) = b.store(b.inbox, "d", "");
    b.svc.no_notice(id).unwrap();
    b.svc.store().delete_message(id).unwrap();
    assert!(b.receive(&[(b.invoices, "d", "")]).is_empty());
}

#[test]
fn what_is_not_new_or_has_gone() {
    let b = mailbox();
    let mut arrivals = Arrivals::default();
    let (id, m) = b.store(b.inbox, "first-sync", "");
    arrivals.add(id, b.inbox, &m, false);
    let (id, m) = b.store(b.inbox, "taken-by-a-rule", "");
    arrivals.add(id, b.inbox, &m, true);
    b.svc.store().delete_message(id).unwrap();
    let (id, m) = b.store(b.inbox, "read-by-a-rule", "");
    arrivals.add(id, b.inbox, &m, true);
    b.svc.store().set_flags(id, rustlook_core::Flags { seen: true, ..m.flags }).unwrap();
    assert!(b.notices(arrivals).is_empty());
    // The one a rule moved gives its notification where it ends up.
    assert_eq!(b.receive(&[(b.invoices, "taken-by-a-rule", "")]), ["taken-by-a-rule"]);
}

#[test]
fn tasks_by_priority() {
    let svc = mailbox().svc;
    let now = Utc::now();
    let calendar_id = svc.store().calendars().unwrap()[0].id;
    for (summary, priority) in [("alta", 1), ("normal", 0), ("baja", 9)] {
        let t = NewTask {
            calendar_id,
            summary: summary.into(),
            due: Some(now),
            priority,
            ..Default::default()
        };
        svc.store().add_task(&t).unwrap();
    }
    let rule = |action, priority| {
        let r = NewNotificationRule {
            kind: NotificationKind::Task,
            action,
            priority: Some(priority),
            ..Default::default()
        };
        svc.store().add_notification_rule(&r).unwrap();
    };
    rule(NotificationAction::Urgent, Priority::High);
    rule(NotificationAction::Mute, Priority::Low);
    let due = || {
        let list = svc.task_notices(now - chrono::Duration::minutes(1), now).unwrap();
        let mut v: Vec<_> = list.into_iter().map(|n| (n.item.task.summary, n.urgent)).collect();
        v.sort();
        v
    };
    assert_eq!(due(), [("alta".to_string(), true), ("normal".into(), false)]);
    let mut c = svc.settings();
    c.tasks.notify_due = false;
    svc.set_settings(&c);
    assert_eq!(due(), [("alta".to_string(), true)]);
}

#[test]
fn news_by_feed() {
    let svc = mailbox().svc;
    let feed = |n: u32| {
        let url = format!("https://example.com/{n}");
        svc.store().add_feed(&url, &url, None).unwrap().id
    };
    let (a, b, c) = (feed(1), feed(2), feed(3));
    let checked = [(a, 2), (b, 3), (c, 4)].map(|(feed_id, new_items)| FeedRefresh {
        feed_id,
        new_items,
        ..Default::default()
    });
    // Off by default.
    assert_eq!(svc.news_notice(&checked).unwrap(), NewsNotice::default());
    for (feed, action) in [(a, NotificationAction::Notify), (b, NotificationAction::Urgent)] {
        let r = NewNotificationRule {
            kind: NotificationKind::News,
            action,
            feed_id: Some(feed),
            ..Default::default()
        };
        svc.store().add_notification_rule(&r).unwrap();
    }
    assert_eq!(svc.news_notice(&checked).unwrap(), NewsNotice { normal: 2, urgent: 3 });
}
