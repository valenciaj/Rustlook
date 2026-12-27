// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use chrono::TimeZone;
use rustlook_core::{
    AuthMethod, GroupMember, NewAccount, NewContact, NewContactGroup, NewEvent, NewNote,
    NewNoteGroup, NewNotificationRule, NewRule, NewTemplate, RuleAction, RuleField, Security,
    ServerConfig, Signature,
};
use std::cell::Cell;

fn template(name: &str, subject: &str, body: &str) -> NewTemplate {
    NewTemplate {
        name: name.into(),
        subject: subject.into(),
        body: body.into(),
        ..Default::default()
    }
}

thread_local!(static CLOCK: Cell<i64> = const { Cell::new(1_800_000_000) });

/// Each call is a second later.
fn now() -> DateTime<Utc> {
    CLOCK.set(CLOCK.get() + 1);
    Utc.timestamp_opt(CLOCK.get(), 0).unwrap()
}

/// A device and the settings it has.
struct Device {
    id: &'static str,
    store: Store,
    settings: Values,
}

type Storage = HashMap<&'static str, Vec<(&'static str, Records)>>;

impl Device {
    fn new(id: &'static str) -> Self {
        let settings = Values::from([("theme".to_string(), json!("system"))]);
        Self { id, store: Store::open_in_memory().unwrap(), settings }
    }

    fn capture(&mut self, others: Option<bool>) {
        let defaults = Device::new("").settings;
        self.store
            .sync_capture(self.id, now(), &PARTS, |_| others, &self.settings, &defaults)
            .unwrap();
    }

    fn sync(&mut self, storage: &mut Storage) -> usize {
        let others = storage.keys().any(|d| *d != self.id);
        self.capture(Some(others));
        for (_, files) in storage.iter().filter(|(d, _)| **d != self.id) {
            for (part, records) in files {
                self.store.sync_merge(part, records, now()).unwrap();
            }
        }
        let mut applied = self.store.sync_apply(self.id, now(), &PARTS).unwrap();
        for (k, v) in &applied.settings {
            match v {
                Some(v) => self.settings.insert(k.clone(), v.clone()),
                None => self.settings.remove(k),
            };
        }
        applied.changed +=
            self.store.sync_settings_applied(&applied.settings, &self.settings).unwrap();
        let files = PARTS.map(|p| (p, self.store.sync_records(p).unwrap())).to_vec();
        storage.insert(self.id, files);
        applied.changed
    }

    fn account(&self, email: &str) -> i64 {
        let server = ServerConfig {
            host: "h".into(),
            port: 1,
            security: Security::Tls,
            username: email.into(),
        };
        let account = NewAccount {
            jmap: None,
            display_name: "x".into(),
            email: email.into(),
            imap: server.clone(),
            smtp: server,
            auth: AuthMethod::Password,
        };
        self.store.create_account(&account).unwrap().id
    }

    fn templates(&self) -> Vec<(String, String)> {
        let mut all: Vec<_> = self
            .store
            .templates()
            .unwrap()
            .into_iter()
            .map(|t| (t.content.name, t.content.body))
            .collect();
        all.sort();
        all
    }

    fn template(&self, name: &str) -> i64 {
        self.store.templates().unwrap().iter().find(|t| t.content.name == name).unwrap().id
    }

    fn edit(&self, id: i64, name: &str, subject: &str, body: &str) {
        let sql = "UPDATE templates SET name = ?2, subject = ?3, body = ?4 WHERE id = ?1";
        self.store.conn.execute(sql, params![id, name, subject, body]).unwrap();
    }

    fn event(&self, calendar_id: i64, summary: &str) -> i64 {
        let start = Utc.with_ymd_and_hms(2027, 1, 8, 10, 0, 0).unwrap();
        let event = NewEvent {
            calendar_id,
            uid: String::new(),
            summary: summary.into(),
            description: String::new(),
            location: String::new(),
            start,
            end: start,
            all_day: false,
            rrule: None,
            reminder: Default::default(),
        };
        self.store.add_event(&event).unwrap().id
    }

    fn count(&self, table: &str) -> i64 {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        self.store.conn.query_row(&sql, [], |r| r.get(0)).unwrap()
    }
}

/// Syncs all of them until nothing changes, and checks that they know the same.
fn settle(storage: &mut Storage, devices: &mut [&mut Device]) {
    for _ in 0..3 {
        devices.iter_mut().for_each(|d| {
            d.sync(storage);
        });
    }
    for d in devices.iter_mut() {
        assert_eq!(d.sync(storage), 0);
    }
    for part in PARTS {
        let first = devices[0].store.sync_records(part).unwrap();
        for d in devices.iter() {
            assert_eq!(d.store.sync_records(part).unwrap(), first, "{part}");
        }
    }
}

/// Every column must be either synced or left out on purpose. If this fails, a migration has
/// added one: put it in `KINDS`, or here if it only makes sense on each device.
#[test]
fn no_column_is_forgotten() {
    let own: &[(&str, &[&str])] = &[
        ("signatures", &["id"]),
        ("templates", &["id", "created_at"]),
        ("text_blocks", &["id"]),
        ("labels", &["id"]),
        ("rules", &["id"]),
        ("saved_searches", &["id"]),
        (
            "calendars",
            &[
                "id",
                "account_id",
                "remote_id",
                "dav_account_id",
                "reminders_read",
                "sync_version",
                "sync_token",
            ],
        ),
        ("events", &["id", "etag", "href", "dirty", "base", "changed_at"]),
        ("tasks", &["id", "etag", "href", "dirty", "base", "changed_at"]),
        (
            "address_books",
            &[
                "id",
                "account_id",
                "remote_id",
                "dav_account_id",
                "sync_version",
                "sync_token",
                "photos_read",
            ],
        ),
        ("contact_groups", &["id"]),
        ("contact_group_members", &["position"]),
        ("note_groups", &["id"]),
        ("notes", &["id"]),
        ("notification_rules", &["id"]),
        ("contacts", &["id", "etag", "href", "dirty", "base", "changed_at"]),
        (
            "feeds",
            &[
                "id",
                "title",
                "site_url",
                "description",
                "etag",
                "last_modified",
                "last_checked",
                "last_error",
                "created_at",
            ],
        ),
    ];
    let store = Store::open_in_memory().unwrap();
    for kind in KINDS {
        let Source::Table(t) = &kind.source else { continue };
        let own = own.iter().find(|(n, _)| *n == t.name).map_or(&[][..], |(_, c)| *c);
        let mut known: Vec<&str> = t.all_columns().chain(own.iter().copied()).collect();
        let mut st = store.conn.prepare("SELECT name FROM pragma_table_info(?1)").unwrap();
        let mut real: Vec<String> =
            st.query_map([t.name], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        known.sort_unstable();
        real.sort_unstable();
        assert_eq!(known, real, "{}", t.name);
    }
}

#[test]
fn changes_reach_the_other_device() {
    let (mut a, mut b, mut storage) = (Device::new("a"), Device::new("b"), Storage::new());
    let (acc_a, _) = (a.account("Ana@example.com"), b.account("otra@example.com"));
    let acc_b = b.account("ana@example.com");
    let folder =
        |d: &Device, acc| d.store.upsert_folder(acc, "Facturas", "Facturas", None).unwrap();
    let folder_a = folder(&a, acc_a);
    a.store.set_signature(acc_a, Some("Ana")).unwrap();
    a.store.save_template(&template("Saludo", "s", "Hola")).unwrap();
    a.settings.insert("theme".into(), json!("dark"));
    let label = a.store.labels().unwrap()[1].id;
    let rule = |action, target_folder_id, label_id| NewRule {
        name: "r".into(),
        account_id: Some(acc_a),
        field: RuleField::From,
        contains: "x".into(),
        action,
        target_folder_id,
        label_id,
    };
    a.store.add_rule(&rule(RuleAction::Move, Some(folder_a), None)).unwrap();
    a.store.add_rule(&rule(RuleAction::Label, None, Some(label))).unwrap();
    a.store.spam_train("m1", &["oferta".into()], true).unwrap();
    let calendar = a.store.calendars().unwrap()[0].id;
    a.event(calendar, "Cena");
    let contact = NewContact {
        address_book_id: a.store.address_books().unwrap()[0].id,
        uid: String::new(),
        full_name: "Luis".into(),
        emails: vec!["luis@example.com".into()],
        phones: vec![],
        organization: String::new(),
        notes: String::new(),
        categories: vec!["Casa".into()],
        ..Default::default()
    };
    a.store.add_contact(&contact).unwrap();

    settle(&mut storage, &mut [&mut a, &mut b]);
    assert_eq!(b.settings["theme"], "dark");
    assert_eq!(b.store.signatures(acc_b).unwrap()[0].body, "Ana");
    assert_eq!(b.templates(), [("Saludo".to_string(), "Hola".to_string())]);
    // The folder is not on `b` yet: its rule waits.
    let rules = b.store.rules().unwrap();
    assert_eq!((rules.len(), rules[0].rule.account_id), (1, Some(acc_b)));
    let folder_b = folder(&b, acc_b);
    b.sync(&mut storage);
    let rules = b.store.rules().unwrap();
    assert!(rules.iter().any(|r| r.rule.target_folder_id == Some(folder_b)));
    assert_eq!(b.store.spam_totals().unwrap().spam, 1);
    assert_eq!((b.count("events"), b.count("contacts")), (1, 1));
    // The calendars and labels every database starts with are not repeated.
    assert_eq!((b.count("calendars"), b.count("address_books"), b.count("labels")), (1, 1, 5));

    // And back.
    b.store.delete_rule(rules[0].id).unwrap();
    b.store.spam_forget("m1").unwrap();
    b.settings.insert("theme".into(), json!("system"));
    settle(&mut storage, &mut [&mut b, &mut a]);
    assert_eq!((a.count("rules"), a.store.spam_totals().unwrap().spam), (1, 0));
    assert_eq!(a.settings["theme"], "system");

    // Removing the account from one device leaves the other as it was.
    b.store.delete_account(acc_b).unwrap();
    settle(&mut storage, &mut [&mut b, &mut a]);
    assert_eq!((a.count("rules"), b.count("rules")), (1, 0));
    // When it is added again, everything comes back.
    let acc_b = b.account("ana@example.com");
    folder(&b, acc_b);
    settle(&mut storage, &mut [&mut b, &mut a]);
    assert_eq!(b.count("rules"), 1);
    assert_eq!(b.store.signatures(acc_b).unwrap()[0].body, "Ana");
}

#[test]
fn a_device_that_joins_does_not_undo_the_others() {
    let (mut a, mut b, mut storage) = (Device::new("a"), Device::new("b"), Storage::new());
    a.settings.insert("theme".into(), json!("dark"));
    a.store.save_template(&template("Saludo", "", "Hola")).unwrap();
    let later = a.store.labels().unwrap()[4].id;
    a.sync(&mut storage);
    a.store.delete_label(later).unwrap();
    a.sync(&mut storage);

    b.settings.insert("theme".into(), json!("light"));
    b.store.save_template(&template("Saludo", "", "Buenas")).unwrap();
    b.store.save_template(&template("Mía", "", "b")).unwrap();
    settle(&mut storage, &mut [&mut b, &mut a]);
    for d in [&a, &b] {
        assert_eq!(d.settings["theme"], "dark");
        // Nothing written is lost, not even with the same name.
        let expected = [("Mía", "b"), ("Saludo", "Hola"), ("Saludo (2)", "Buenas")];
        assert_eq!(d.templates(), expected.map(|(n, t)| (n.to_string(), t.to_string())));
        assert_eq!(d.count("labels"), 4);
    }
}

#[test]
fn changes_on_both_at_once() {
    let (mut a, mut b, mut storage) = (Device::new("a"), Device::new("b"), Storage::new());
    a.store.save_template(&template("T", "", "0")).unwrap();
    a.store.save_template(&template("Otra", "", "0")).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);

    // The same text: the newest stays and the other is kept apart. Different fields: both.
    let id = a.template("T");
    a.edit(id, "T", "asunto", "A");
    a.capture(None);
    let id = b.template("T");
    b.edit(id, "T2", "", "B");
    // Deleted on one and edited on the other: the edit wins.
    a.store.delete_template(a.template("Otra")).unwrap();
    let id = b.template("Otra");
    b.edit(id, "Otra", "", "1");
    settle(&mut storage, &mut [&mut a, &mut b]);
    for d in [&a, &b] {
        let expected = [("Otra", "1"), ("T2", "B"), ("T2 (2)", "A")];
        assert_eq!(d.templates(), expected.map(|(n, t)| (n.to_string(), t.to_string())));
        let t = d.store.templates().unwrap().into_iter().find(|t| t.content.name == "T2").unwrap();
        assert_eq!(t.content.subject, "asunto");
    }

    // Names swapped, and a new one that takes a name in use on the other.
    a.store.delete_template(a.template("T2 (2)")).unwrap();
    a.edit(a.template("T2"), "T3", "", "B");
    a.capture(None);
    b.store.save_template(&template("T3", "", "nueva")).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    let names = |d: &Device| d.templates().into_iter().map(|t| t.1).collect::<HashSet<_>>();
    assert_eq!((names(&a), a.count("templates")), (names(&b), 3));
}

#[test]
fn a_calendar_with_something_new_is_not_deleted() {
    let (mut a, mut b, mut storage) = (Device::new("a"), Device::new("b"), Storage::new());
    let new = rustlook_core::NewCalendar {
        name: "Familia".into(),
        color: None,
        account_id: None,
        remote_id: None,
    };
    let id = a.store.add_calendar(&new).unwrap().id;
    a.event(id, "vieja");
    settle(&mut storage, &mut [&mut a, &mut b]);
    a.store.delete_calendar(id).unwrap();
    a.sync(&mut storage);
    let id = b.store.calendars().unwrap()[1].id;
    b.event(id, "nueva");
    settle(&mut storage, &mut [&mut b, &mut a]);
    for d in [&a, &b] {
        assert_eq!((d.count("calendars"), d.count("events")), (2, 1));
    }
    // With nothing new, it does go.
    a.store.delete_calendar(a.store.calendars().unwrap()[1].id).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    assert_eq!((b.count("calendars"), b.count("events")), (1, 0));
}

#[test]
fn snoozed_messages() {
    let (mut a, mut b, mut storage) = (Device::new("a"), Device::new("b"), Storage::new());
    let message = |d: &Device, folder: i64| {
        let sql =
            "INSERT INTO messages (folder_id, uid, message_id, date) VALUES (?1, 1, 'm@x', ?2)";
        d.store.conn.execute(sql, params![folder, now().to_rfc3339()]).unwrap();
        d.store.conn.last_insert_rowid()
    };
    let inbox = |d: &Device| {
        let acc = d.account("ana@example.com");
        d.store
            .upsert_folder(acc, "INBOX", "INBOX", Some(rustlook_core::FolderRole::Inbox))
            .unwrap()
    };
    let (in_a, in_b) = (inbox(&a), inbox(&b));
    let m = message(&a, in_a);
    let until = now() + chrono::Duration::days(1);
    a.store.set_snoozed(m, Some(until)).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    // It has not been downloaded there yet.
    message(&b, in_b);
    b.sync(&mut storage);
    assert_eq!(b.store.snoozed_messages().unwrap()[0].snoozed_until, Some(until));
    // Downloaded again from scratch: still snoozed on both.
    b.store.clear_folder(in_b).unwrap();
    b.sync(&mut storage);
    message(&b, in_b);
    settle(&mut storage, &mut [&mut b, &mut a]);
    assert_eq!((a.store.snoozed_count().unwrap(), b.store.snoozed_count().unwrap()), (1, 1));
    // Brought back by hand: on both. By itself: each device sees to it.
    b.store.set_snoozed(1, None).unwrap();
    settle(&mut storage, &mut [&mut b, &mut a]);
    assert_eq!(a.store.snoozed_count().unwrap(), 0);
    a.store.set_snoozed(m, Some(until)).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    CLOCK.set(until.timestamp() + 10);
    a.store.wake_snoozed(now()).unwrap();
    a.sync(&mut storage);
    b.sync(&mut storage);
    assert_eq!(b.store.wake_snoozed(now()).unwrap().len(), 1);
}

#[test]
fn what_a_newer_version_sends_is_kept_and_passed_on() {
    let (mut b, mut storage) = (Device::new("b"), Storage::new());
    let mut r = Record::default();
    r.change("a", 5_000, false, [("x".to_string(), json!(1))]);
    let mut feed = Record::default();
    let url = "https://example.com/rss";
    feed.change("a", 5_000, false, [("url".to_string(), json!(url)), ("future".into(), json!(1))]);
    let news = Records::from([
        ("hologram".to_string(), BTreeMap::from([("k".to_string(), r)])),
        ("feed".to_string(), BTreeMap::from([(url.to_string(), feed)])),
    ]);
    storage.insert("a", vec![(NEWS, news.clone())]);
    b.sync(&mut storage);
    assert_eq!(b.count("feeds"), 1);
    b.store.conn.execute("UPDATE feeds SET folder = 'x'", []).unwrap();
    b.sync(&mut storage);
    let sent = b.store.sync_records(NEWS).unwrap();
    assert_eq!(sent["hologram"], news["hologram"]);
    let fields = &sent["feed"][url].fields;
    assert_eq!((&fields["future"].value, &fields["folder"].value), (&json!(1), &json!("x")));
}

#[test]
fn signatures_with_several_defaults() {
    let (mut a, mut b, mut storage) = (Device::new("a"), Device::new("b"), Storage::new());
    let (acc_a, acc_b) = (a.account("ana@example.com"), b.account("ana@example.com"));
    let signature = |name: &str, default| Signature {
        name: name.into(),
        body: name.into(),
        html: Some(format!("<p>{name}</p>")),
        default,
        ..Default::default()
    };
    let all = [signature("Uno", true), signature("Dos", false), signature("Tres", false)];
    a.store.set_signatures(acc_a, &all).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    let all = a.store.signatures(acc_a).unwrap();
    assert!(all[2].html.is_some());
    assert_eq!(b.store.signatures(acc_b).unwrap(), all);

    // Another default on each at once: they agree on one.
    let choose = |d: &Device, acc, name: &str| {
        let mut all = d.store.signatures(acc).unwrap();
        all.iter_mut().for_each(|s| s.default = s.name == name);
        d.store.set_signatures(acc, &all).unwrap();
    };
    choose(&a, acc_a, "Dos");
    choose(&b, acc_b, "Tres");
    settle(&mut storage, &mut [&mut a, &mut b]);
    for (d, acc) in [(&a, acc_a), (&b, acc_b)] {
        let all = d.store.signatures(acc).unwrap();
        let default: Vec<_> = all.iter().filter(|s| s.default).map(|s| s.name.as_str()).collect();
        assert_eq!((all.len(), default), (3, vec!["Dos"]));
    }
}

#[test]
fn text_and_format_come_from_the_same_device() {
    let (mut a, mut b, mut storage) = (Device::new("a"), Device::new("b"), Storage::new());
    a.store.save_template(&template("T", "", "0")).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    b.edit(b.template("T"), "T", "", "texto de b");
    b.capture(None);
    let html = Some("<b>0</b>".to_string());
    a.store.save_template(&NewTemplate { html, ..template("T", "", "0") }).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    for d in [&a, &b] {
        let all = d.store.templates().unwrap();
        let t = &all.iter().find(|t| t.content.name == "T").unwrap().content;
        assert!(t.body == "0" && t.html.as_ref().unwrap().contains("<b>0</b>"));
        assert!(d.templates().contains(&("T (2)".into(), "texto de b".into())));
    }
}

#[test]
fn notes_and_their_groups() {
    let (mut a, mut b, mut storage) = (Device::new("a"), Device::new("b"), Storage::new());
    let group =
        |d: &Device| d.store.add_note_group(&NewNoteGroup { name: "Casa".into() }).unwrap().id;
    let note = |d: &Device, group_id, title: &str, body: &str| {
        let new =
            NewNote { title: title.into(), body: body.into(), group_id, ..Default::default() };
        d.store.add_note(&new).unwrap();
    };
    let notes = |d: &Device| {
        let sql = "SELECT title || ':' || body || ':' || COALESCE(g.name, '') FROM notes
                   LEFT JOIN note_groups g ON g.id = group_id ORDER BY 1";
        let mut st = d.store.conn.prepare(sql).unwrap();
        let rows = st.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect::<Vec<_>>()
    };
    // The same group on both is one.
    let (in_a, in_b) = (group(&a), group(&b));
    note(&a, Some(in_a), "Compra", "pan");
    note(&b, Some(in_b), "", "suelta");
    settle(&mut storage, &mut [&mut a, &mut b]);
    assert_eq!(b.count("note_groups"), 1);
    for d in [&a, &b] {
        assert_eq!(notes(d), [":suelta:Casa", "Compra:pan:Casa"]);
    }
    let write = |d: &Device, body: &str| {
        d.store.conn.execute("UPDATE notes SET body = ?1 WHERE title = 'Compra'", [body]).unwrap();
    };
    write(&a, "pan y leche");
    write(&b, "pan y huevos");
    a.store.delete_note_group(in_a).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    for d in [&a, &b] {
        assert_eq!(notes(d), [":suelta:", "Compra (2):pan y leche:", "Compra:pan y huevos:"]);
        assert_eq!(d.count("note_groups"), 0);
    }
}

#[test]
fn contact_groups_and_photos() {
    let (mut a, mut b, mut storage) = (Device::new("a"), Device::new("b"), Storage::new());
    let contact = |d: &Device, book, name: &str| {
        let new = NewContact {
            address_book_id: book,
            uid: format!("uid-{name}"),
            full_name: name.into(),
            emails: vec![format!("{name}@example.com")],
            ..Default::default()
        };
        d.store.add_contact(&new).unwrap().id
    };
    // The address book of a server, only on `a` for now.
    let dav = |d: &Device| {
        let c = &d.store.conn;
        c.execute("INSERT INTO dav_accounts (name, url, username) VALUES ('n', 'u', 'ana')", [])
            .unwrap();
        let sql = "INSERT INTO address_books (name, dav_account_id) VALUES ('Nube', ?1)";
        c.execute(sql, [c.last_insert_rowid()]).unwrap();
        c.last_insert_rowid()
    };
    let luis = contact(&a, 1, "luis");
    let eva = contact(&a, dav(&a), "eva");
    a.store.set_contact_photo(luis, Some(&[0, 159, 255])).unwrap();
    a.store.set_contact_photo(eva, Some(&[1])).unwrap();
    let member =
        |contact_id, email: &str| GroupMember { contact_id, name: None, email: email.into() };
    let members = vec![
        member(Some(luis), "luis@example.com"),
        member(Some(eva), "eva@example.com"),
        member(None, "pau@example.com"),
    ];
    let new = NewContactGroup { name: "Equipo".into(), members: members.clone() };
    let group = a.store.add_contact_group(&new).unwrap().id;
    settle(&mut storage, &mut [&mut a, &mut b]);
    let emails = |d: &Device| {
        let groups = d.store.contact_groups().unwrap();
        let mut all: Vec<_> = groups[0].group.members.iter().map(|m| m.email.clone()).collect();
        all.sort();
        all.join(" ").replace("@example.com", "")
    };
    assert_eq!(emails(&b), "eva luis pau");
    let in_b = b.store.contact_groups().unwrap()[0].group.members.clone();
    let luis_b = in_b.iter().find_map(|m| m.contact_id).unwrap();
    assert_eq!(b.store.contact_photo(luis_b).unwrap().as_deref(), Some(&[0, 159, 255][..]));
    assert_eq!((b.count("contacts"), b.count("contact_photos")), (1, 1));

    // Added on both at once: nobody is lost. Someone is taken out.
    let mut more = members[..2].to_vec();
    more.push(member(None, "de-a@example.com"));
    a.store
        .update_contact_group(group, &NewContactGroup { name: "Equipo".into(), members: more })
        .unwrap();
    let mut more = in_b.clone();
    more.push(member(None, "de-b@example.com"));
    let id = b.store.contact_groups().unwrap()[0].id;
    b.store
        .update_contact_group(id, &NewContactGroup { name: "Equipo".into(), members: more })
        .unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    assert_eq!(
        (emails(&a), emails(&b)),
        ("de-a de-b eva luis".into(), "de-a de-b eva luis".into())
    );

    // Removing the account of a contact takes nobody out; deleting a contact does.
    a.store.conn.execute("DELETE FROM dav_accounts", []).unwrap();
    a.store.delete_contact(luis).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    assert_eq!((emails(&a), emails(&b)), ("de-a de-b eva".into(), "de-a de-b eva".into()));
    assert_eq!(b.count("contact_photos"), 0);
    b.store.delete_contact_group(id).unwrap();
    settle(&mut storage, &mut [&mut b, &mut a]);
    assert_eq!((a.count("contact_groups"), a.count("contact_group_members")), (0, 0));
}

#[test]
fn notification_rules_wait_for_what_they_name() {
    let (mut a, mut b, mut storage) = (Device::new("a"), Device::new("b"), Storage::new());
    let acc_a = a.account("ana@example.com");
    let mail = |account_id| NewNotificationRule {
        kind: rustlook_core::NotificationKind::Mail,
        action: rustlook_core::NotificationAction::Mute,
        account_id,
        folder_id: None,
        sender: "tienda".into(),
        priority: None,
        calendar_id: None,
        feed_id: None,
    };
    a.store.add_notification_rule(&mail(Some(acc_a))).unwrap();
    a.store.add_notification_rule(&mail(None)).unwrap();
    settle(&mut storage, &mut [&mut a, &mut b]);
    // Without its account, it would silence every other one.
    assert_eq!(b.count("notification_rules"), 1);
    let acc_b = b.account("ana@example.com");
    settle(&mut storage, &mut [&mut b, &mut a]);
    let rules = b.store.notification_rules().unwrap();
    assert!(rules.iter().any(|r| r.rule == mail(Some(acc_b))) && rules.len() == 2);
}
