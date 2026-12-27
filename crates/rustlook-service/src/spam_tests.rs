use super::*;
use rustlook_core::config::Config;
use rustlook_core::{Address, Flags, NewAccount, NewContact, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use std::sync::Arc;

fn new_msg(uid: u32, from: &str, subject: &str, body: &str, raw: Option<&str>) -> NewMessage {
    NewMessage {
        uid,
        message_id: Some(format!("<{uid}@test>")),
        in_reply_to: None,
        references: vec![],
        subject: subject.into(),
        from: Some(Address { name: None, email: from.into() }),
        to: vec![],
        cc: vec![],
        date: chrono::Utc::now(),
        flags: Flags::default(),
        size: 10,
        body_text: Some(body.into()),
        body_html: None,
        raw: raw.map(|r| r.as_bytes().to_vec()),
        attachments: vec![],
        keywords: vec![],
    }
}

#[tokio::test]
async fn verdicts_follow_training_contacts_and_server_flag() {
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let mut cfg = Config::default();
    cfg.spam.min_trained = 2;
    svc.set_settings(&cfg);
    let s =
        ServerConfig { host: "h".into(), port: 993, security: Security::Tls, username: "u".into() };
    let acc = svc
        .add_account(
            &NewAccount {
                auth: Default::default(),
                display_name: "Ana".into(),
                email: "ana@example.com".into(),
                imap: s.clone(),
                smtp: s,
                jmap: None,
            },
            "pw",
        )
        .await
        .unwrap();
    let inbox =
        svc.store().upsert_folder(acc.id, "INBOX", "Entrada", Some(FolderRole::Inbox)).unwrap();
    let spammy =
        "Gana dinero gratis desde casa, oferta exclusiva, haz clic http://dinero-facil.biz";
    let hammy = "Revisamos el presupuesto del proyecto en la reunión del lunes";
    let mut ids = vec![];
    for (i, (from, body)) in [
        ("a@ofertas.biz", spammy),
        ("b@ofertas.biz", spammy),
        ("marta@empresa.es", hammy),
        ("luis@empresa.es", hammy),
    ]
    .iter()
    .enumerate()
    {
        let id = svc
            .store()
            .upsert_message(inbox, &new_msg(i as u32 + 1, from, "x", body, None))
            .unwrap();
        ids.push(id);
    }
    // Without learning, nothing is set aside.
    let new_spam = new_msg(9, "c@ofertas.biz", "Oferta", spammy, None);
    assert_eq!(svc.spam_verdict(&new_spam).unwrap(), Verdict::Keep);
    assert!(svc.train_spam(ids[0], true).unwrap());
    assert!(!svc.train_spam(ids[0], true).unwrap());
    svc.train_spam(ids[1], true).unwrap();
    svc.train_spam(ids[2], false).unwrap();
    assert!(!svc.spam_ready().unwrap());
    svc.train_spam(ids[3], false).unwrap();
    assert!(svc.spam_ready().unwrap());

    assert!(matches!(svc.spam_verdict(&new_spam).unwrap(), Verdict::Score(s) if s > 0.9));
    let ham = new_msg(10, "pepe@empresa.es", "Proyecto", hammy, None);
    assert_eq!(svc.spam_verdict(&ham).unwrap(), Verdict::Keep);
    assert!(svc.spam_score_of(ids[2]).unwrap() < 0.1);

    // Someone in the address book is never spam.
    let book = svc.store().address_books().unwrap()[0].id;
    svc.store()
        .add_contact(&NewContact {
            address_book_id: book,
            full_name: "C".into(),
            emails: vec!["C@Ofertas.biz".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(svc.spam_verdict(&new_spam).unwrap(), Verdict::Keep);

    // The server's mark, even if the filter does not see it.
    let flagged =
        new_msg(11, "x@y.es", "Hola", hammy, Some("From: x@y.es\r\nX-Spam-Flag: YES\r\n\r\nhola"));
    assert_eq!(svc.spam_verdict(&flagged).unwrap(), Verdict::ServerFlag);
    cfg.spam.trust_server = false;
    svc.set_settings(&cfg);
    assert_eq!(svc.spam_verdict(&flagged).unwrap(), Verdict::Keep);
    cfg.spam.enabled = false;
    svc.set_settings(&cfg);
    assert_eq!(svc.spam_verdict(&new_spam).unwrap(), Verdict::Keep);

    svc.spam_reset().unwrap();
    assert_eq!(svc.spam_stats().unwrap(), SpamTotals::default());
}
