// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures of the people of a message: those of the contacts and the one the sender puts in the
//! message (`Face`, `X-Face` or a vCard attached). Nothing is looked up on the internet: that would
//! tell others who the user writes to.
//!
//! A picture makes a message look trustworthy, and both the address and the picture can be forged.
//! So if there is any doubt about who sends it, it is shown without a picture.

use crate::{Result, Service};
use rustlook_core::{FolderRole, MessageSummary, photo};
use rustlook_dav::vcard::{self, Photo};
use rustlook_phishing::{Input, Known};
use std::collections::HashMap;
use std::sync::Arc;

/// The headers go at the start. Longer ones are not read to the end.
const HEADERS: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarSource {
    /// From the user's contacts.
    Contact,
    /// It came in the message: whoever sent it chose it.
    Message,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Avatar {
    pub source: AvatarSource,
    /// Image file of one of the kinds of [`photo::media_type`].
    pub data: Arc<Vec<u8>>,
}

/// What is known about people, read once for many messages.
struct People {
    own: Vec<String>,
    contacts: Vec<(String, Vec<String>)>,
    /// Contact with the picture of each address.
    with_photo: HashMap<String, i64>,
    /// Already read, by contact.
    photos: HashMap<i64, Option<Arc<Vec<u8>>>>,
}

fn key(email: &str) -> String {
    email.trim().to_lowercase()
}

impl Service {
    fn people(&self) -> Result<People> {
        let own = self.own_addresses()?;
        let store = self.store();
        Ok(People {
            own,
            contacts: store.contact_emails()?,
            with_photo: store.photo_addresses()?,
            photos: HashMap::new(),
        })
    }

    /// Pictures of the senders of these messages. Those without one are missing.
    pub fn sender_avatars(&self, messages: &[i64]) -> Result<HashMap<i64, Avatar>> {
        let mut people = self.people()?;
        let mut out = HashMap::new();
        for &id in messages {
            // It may have been deleted in the meantime.
            let message = self.store().message(id);
            let Ok(m) = message else { continue };
            let Some(from) = m.from.as_ref().map(|a| key(&a.email)) else { continue };
            if let Some(a) = self.avatars_of(&m, &[from], &mut people)?.into_values().next() {
                out.insert(id, a);
            }
        }
        Ok(out)
    }

    /// Pictures of the sender and the recipients of a message, by address in lowercase.
    pub fn message_avatars(&self, id: i64) -> Result<HashMap<String, Avatar>> {
        let m = self.store().message(id)?;
        let who: Vec<String> =
            m.from.iter().chain(&m.to).chain(&m.cc).map(|a| key(&a.email)).collect();
        self.avatars_of(&m, &who, &mut self.people()?)
    }

    fn avatars_of(
        &self,
        m: &MessageSummary,
        who: &[String],
        people: &mut People,
    ) -> Result<HashMap<String, Avatar>> {
        let mut found = HashMap::new();
        for email in who {
            if let Some(data) = self.contact_picture(email, people)? {
                found.insert(email.clone(), Avatar { source: AvatarSource::Contact, data });
            }
        }
        let start = self.store().message_start(m.id, HEADERS)?.unwrap_or_default();
        let from = m.from.as_ref().map(|a| key(&a.email)).unwrap_or_default();
        for (email, data) in self.sent_pictures(m, &start, &from, who)? {
            let avatar = Avatar { source: AvatarSource::Message, data: Arc::new(data) };
            // The one in the contacts is the good one.
            found.entry(email).or_insert(avatar);
        }
        let risky =
            found.contains_key(&from) || found.values().any(|a| a.source == AvatarSource::Message);
        if risky && !self.sender_is_clear(m, &start, people)? {
            found.remove(&from);
            found.retain(|_, a| a.source == AvatarSource::Contact);
        }
        Ok(found)
    }

    fn contact_picture(&self, email: &str, people: &mut People) -> Result<Option<Arc<Vec<u8>>>> {
        let Some(&id) = people.with_photo.get(email) else { return Ok(None) };
        if let Some(known) = people.photos.get(&id) {
            return Ok(known.clone());
        }
        let data = self.store().contact_photo(id)?;
        let data = data.filter(|d| photo::media_type(d).is_some()).map(Arc::new);
        people.photos.insert(id, data.clone());
        Ok(data)
    }

    /// Pictures inside the message for the addresses in `who`.
    fn sent_pictures(
        &self,
        m: &MessageSummary,
        start: &[u8],
        from: &str,
        who: &[String],
    ) -> Result<Vec<(String, Vec<u8>)>> {
        let mut out = Vec::new();
        if !from.is_empty()
            && let Some(data) = rustlook_mail::picture::sender_picture(start)
        {
            out.push((from.to_string(), data));
        }
        if !m.has_attachments {
            return Ok(out);
        }
        let store = self.store();
        for a in store.attachments(m.id)? {
            let name = a.filename.as_deref().unwrap_or_default().to_lowercase();
            let card = matches!(
                a.content_type.as_str(),
                "text/vcard" | "text/x-vcard" | "text/directory" | "application/vcard"
            ) || name.ends_with(".vcf");
            // Base64 takes a third more than the picture.
            if !card || a.remote || a.size as usize > photo::MAX_BYTES * 3 / 2 {
                continue;
            }
            let Some(data) = store.attachment_data(a.id)?.1 else { continue };
            // A card that only links to the picture is not followed: it would tell the sender that
            // the message has been read.
            let Some(vcard::Card { emails, photo: Some(Photo::Data(data)), .. }) =
                vcard::parse_card(&String::from_utf8_lossy(&data))
            else {
                continue;
            };
            let emails: Vec<String> = emails.iter().map(|e| key(e)).collect();
            out.extend(
                who.iter().filter(|w| emails.contains(w)).map(|w| (w.clone(), data.clone())),
            );
        }
        Ok(out)
    }

    /// Is there nothing that makes the sender suspicious? Only the headers are looked at.
    fn sender_is_clear(&self, m: &MessageSummary, start: &[u8], people: &People) -> Result<bool> {
        let imap_host = {
            let store = self.store();
            let folder = store.folder(m.folder_id)?;
            match folder.role {
                Some(FolderRole::Sent | FolderRole::Drafts) => return Ok(true),
                Some(FolderRole::Junk) => return Ok(false),
                _ => store.account(folder.account_id)?.mail_host(),
            }
        };
        let input = Input {
            from_name: m.from.as_ref().and_then(|a| a.name.as_deref()),
            from_email: m.from.as_ref().map(|a| a.email.as_str()),
            raw: Some(start),
            ..Default::default()
        };
        let known = Known { own: &people.own, contacts: &people.contacts, imap_host: &imap_host };
        Ok(rustlook_phishing::check(&input, &known).is_none())
    }
}

#[cfg(test)]
#[path = "avatars_tests.rs"]
mod tests;
