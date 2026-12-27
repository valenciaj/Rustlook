use super::*;
use rustlook_core::*;
use rustlook_secrets::MemorySecrets;
use std::sync::Arc;

#[test]
fn reports_use_contacts_headers_and_folder() {
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let server = ServerConfig {
        host: "imap.example.com".into(),
        port: 993,
        security: Security::Tls,
        username: "ana".into(),
    };
    let raw = b"Authentication-Results: mx.example.com; dmarc=fail (p=reject)\r\n\
From: Luis Perez <luis@banco.com>\r\nSubject: x\r\n\r\nhola";
    let (inbox, sent) = {
        let mut s = svc.store();
        let acc = s
            .create_account(&NewAccount {
                auth: Default::default(),
                display_name: "Ana".into(),
                email: "ana@example.com".into(),
                imap: server.clone(),
                smtp: server,
                jmap: None,
            })
            .unwrap();
        let book = s.address_books().unwrap()[0].id;
        s.add_contact(&NewContact {
            uid: String::new(),
            address_book_id: book,
            full_name: "Luis Perez".into(),
            emails: vec!["luis@example.org".into()],
            phones: vec![],
            organization: String::new(),
            notes: String::new(),
        })
        .unwrap();
        let msg = rustlook_mail::parse::parse_message(1, Flags::default(), 10, None, raw);
        let inbox = s.upsert_folder(acc.id, "INBOX", "INBOX", Some(FolderRole::Inbox)).unwrap();
        let sent = s.upsert_folder(acc.id, "Sent", "Sent", Some(FolderRole::Sent)).unwrap();
        (s.upsert_message(inbox, &msg).unwrap(), s.upsert_message(sent, &msg).unwrap())
    };

    let verify = PhishingReason::SenderNotVerified { domain: "banco.com".into() };
    let contact = PhishingReason::ContactOtherAddress {
        name: "Luis Perez".into(),
        actual: "luis@banco.com".into(),
    };
    let r = svc.phishing_report(inbox).unwrap().unwrap();
    assert_eq!(r, PhishingReport { level: PhishingLevel::Danger, reasons: vec![verify, contact] });
    // The body of an opened message is looked at too.
    let html = "<input type=password>";
    let r = svc.phishing_report_with(inbox, Some((None, Some(html)))).unwrap().unwrap();
    assert!(r.reasons.contains(&PhishingReason::PasswordForm));

    assert_eq!(svc.phishing_report(sent).unwrap(), None, "written by the user");
    assert!(svc.phishing_report(999).is_err());
}
