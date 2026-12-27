// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use rustlook_core::*;
use rustlook_secrets::MemorySecrets;

const CONTACT: &[u8] = b"GIF89a\x01\0\x01\0\0\0\0;";
/// The same with another width, in base64.
const SENT: &str = "R0lGODlhAgABAAAAADs=";

struct Mailbox {
    svc: Service,
    inbox: i64,
    junk: i64,
    uid: u32,
}

impl Mailbox {
    /// With Luis among the contacts, with a picture.
    fn new() -> Self {
        let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
        let server = ServerConfig {
            host: "imap.example.com".into(),
            port: 993,
            security: Security::Tls,
            username: "ana".into(),
        };
        let (inbox, junk) = {
            let s = svc.store();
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
            let c = s
                .add_contact(&NewContact {
                    address_book_id: s.address_books().unwrap()[0].id,
                    full_name: "Luis Perez".into(),
                    emails: vec!["Luis@example.org".into()],
                    ..Default::default()
                })
                .unwrap();
            s.set_contact_photo(c.id, Some(CONTACT)).unwrap();
            let folder = |name, role| s.upsert_folder(acc.id, name, name, Some(role)).unwrap();
            (folder("INBOX", FolderRole::Inbox), folder("Junk", FolderRole::Junk))
        };
        Self { svc, inbox, junk, uid: 0 }
    }

    fn receive(&mut self, folder: i64, raw: &str) -> i64 {
        self.uid += 1;
        let raw = raw.replace('\n', "\r\n");
        let m = rustlook_mail::parse::parse_message(
            self.uid,
            Flags::default(),
            10,
            None,
            raw.as_bytes(),
        );
        self.svc.store().upsert_message(folder, &m).unwrap()
    }

    fn source(&self, id: i64) -> Option<AvatarSource> {
        let sender = self.svc.sender_avatars(&[id]).unwrap().remove(&id);
        let from = self.svc.store().message(id).unwrap().from.unwrap().email.to_lowercase();
        assert_eq!(self.svc.message_avatars(id).unwrap().get(&from), sender.as_ref());
        sender.map(|a| a.source)
    }
}

#[test]
fn from_contacts_and_from_the_message() {
    let mut b = Mailbox::new();
    let inbox = b.inbox;
    let known = b.receive(inbox, "From: Luis Perez <luis@Example.org>\nSubject: x\n\nHola");
    assert_eq!(b.source(known), Some(AvatarSource::Contact));
    let both = b.receive(inbox, &format!("From: luis@example.org\nFace: {SENT}\n\nHola"));
    assert_eq!(b.source(both), Some(AvatarSource::Contact), "the contact's goes first");
    let sent = b.receive(inbox, &format!("From: Eva <eva@example.net>\nFace: {SENT}\n\nHola"));
    assert_eq!(b.source(sent), Some(AvatarSource::Message));
    let none = b.receive(inbox, "From: Eva <eva@example.net>\n\nHola");
    assert_eq!(b.source(none), None);
    assert!(b.svc.sender_avatars(&[999]).unwrap().is_empty(), "deleted");
}

#[test]
fn doubtful_senders_have_no_picture() {
    let mut b = Mailbox::new();
    let (inbox, junk) = (b.inbox, b.junk);
    // Forged address of a contact.
    let fail = "Authentication-Results: mx.example.com; dmarc=fail (p=none)\n";
    let id = b.receive(inbox, &format!("{fail}From: luis@example.org\nTo: luis@example.org\n\nx"));
    assert_eq!(b.svc.sender_avatars(&[id]).unwrap().len(), 0);
    // The name of a contact with another address and a picture of their own.
    let id = b.receive(inbox, &format!("From: Luis Perez <l@evil.net>\nFace: {SENT}\n\nx"));
    assert_eq!(b.source(id), None);
    let id = b.receive(junk, &format!("From: Eva <eva@example.net>\nFace: {SENT}\n\nx"));
    assert_eq!(b.source(id), None);
    // The recipients that are contacts keep theirs.
    let id = b.receive(junk, "From: eva@example.net\nTo: luis@example.org\n\nx");
    assert_eq!(b.svc.message_avatars(id).unwrap().len(), 1);
}

#[test]
fn attached_cards_only_speak_for_their_addresses() {
    let mut b = Mailbox::new();
    let inbox = b.inbox;
    let mut with_card = |photo: &str| {
        b.receive(
            inbox,
            &format!(
                "From: Eva <eva@example.net>\nTo: Leo <leo@example.net>, ana@example.com\n\
                 MIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=M\n\n\
                 --M\nContent-Type: text/plain\n\nHola\n\
                 --M\nContent-Type: text/vcard; name=\"leo.vcf\"\n\
                 Content-Disposition: attachment; filename=\"leo.vcf\"\n\n\
                 BEGIN:VCARD\nVERSION:3.0\nFN:Leo\nEMAIL:LEO@example.net\n{photo}\nEND:VCARD\n\
                 --M--\n"
            ),
        )
    };
    let id = with_card(&format!("PHOTO;ENCODING=b;TYPE=GIF:{SENT}"));
    let link = with_card("PHOTO;VALUE=uri:https://example.net/leo.gif");
    let found = b.svc.message_avatars(id).unwrap();
    assert_eq!(found.keys().collect::<Vec<_>>(), ["leo@example.net"]);
    assert_eq!(found["leo@example.net"].source, AvatarSource::Message);
    assert_eq!(b.source(id), None, "Eva is not in the card");
    assert!(b.svc.message_avatars(link).unwrap().is_empty());
}
