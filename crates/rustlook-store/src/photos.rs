// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures of the contacts, and the start of the messages, where the sender may put one.

use crate::{Result, Store};
use rusqlite::{MAIN_DB, OptionalExtension, params};
use std::collections::HashMap;

impl Store {
    /// Stores the picture of a contact, or removes it. It is not a change to upload by itself.
    pub fn set_contact_photo(&self, id: i64, data: Option<&[u8]>) -> Result<()> {
        match data {
            Some(data) => self.conn.execute(
                "INSERT INTO contact_photos (contact_id, data) VALUES (?1, ?2)
                 ON CONFLICT (contact_id) DO UPDATE SET data = excluded.data",
                params![id, data],
            )?,
            None => self.conn.execute("DELETE FROM contact_photos WHERE contact_id = ?1", [id])?,
        };
        Ok(())
    }

    pub fn contact_photo(&self, id: i64) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .prepare_cached("SELECT data FROM contact_photos WHERE contact_id = ?1")?
            .query_row([id], |r| r.get(0))
            .optional()?)
    }

    /// Which contact has the picture of each address (in lowercase).
    pub fn photo_addresses(&self) -> Result<HashMap<String, i64>> {
        let mut st = self.conn.prepare_cached(
            "SELECT c.id, c.emails FROM contacts c JOIN contact_photos p ON p.contact_id = c.id
             ORDER BY c.id DESC",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        let mut all = HashMap::new();
        for row in rows {
            let (id, emails) = row?;
            all.extend(emails.lines().map(|e| (e.trim().to_lowercase(), id)));
        }
        Ok(all)
    }

    /// Does this address book still have to be read from its server to get the pictures?
    pub fn photos_to_read(&self, address_book_id: i64) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT photos_read = 0 FROM address_books WHERE id = ?1",
            [address_book_id],
            |r| r.get(0),
        )?)
    }

    pub fn set_photos_read(&self, address_book_id: i64) -> Result<()> {
        self.conn
            .execute("UPDATE address_books SET photos_read = 1 WHERE id = ?1", [address_book_id])?;
        Ok(())
    }

    /// The first `max` bytes of the raw message, if it is stored, without reading the rest: it may
    /// have big attachments.
    pub fn message_start(&self, id: i64, max: usize) -> Result<Option<Vec<u8>>> {
        let stored: bool = self
            .conn
            .prepare_cached("SELECT raw IS NOT NULL FROM message_bodies WHERE message_id = ?1")?
            .query_row([id], |r| r.get(0))
            .optional()?
            .unwrap_or_default();
        if !stored {
            return Ok(None);
        }
        let blob = self.conn.blob_open(MAIN_DB, "message_bodies", "raw", id, true)?;
        let mut start = vec![0; blob.len().min(max)];
        blob.read_at_exact(&mut start, 0)?;
        Ok(Some(start))
    }
}

#[cfg(test)]
mod tests {
    use crate::Store;
    use rustlook_core::NewContact;

    #[test]
    fn photos_follow_their_contact() {
        let s = Store::open_in_memory().unwrap();
        let add = |name: &str, email: &str| {
            let c = NewContact {
                address_book_id: 1,
                full_name: name.into(),
                emails: vec![email.into()],
                ..Default::default()
            };
            s.add_contact(&c).unwrap().id
        };
        let (a, b) = (add("Eva", "Eva@x.es"), add("Eva R.", "e@x.es"));
        s.set_contact_photo(b, Some(b"1")).unwrap();
        s.set_contact_photo(b, Some(b"2")).unwrap();
        assert_eq!(s.photo_addresses().unwrap(), [("e@x.es".to_string(), b)].into());
        // On merging, the one that is kept gets it if it has none.
        s.merge_contacts(&[a, b]).unwrap();
        assert_eq!(s.contact_photo(a).unwrap().as_deref(), Some(&b"2"[..]));
        assert_eq!(s.contact_photo(b).unwrap(), None);
        assert_eq!(s.photo_addresses().unwrap()["eva@x.es"], a);
        s.set_contact_photo(a, None).unwrap();
        assert!(s.photo_addresses().unwrap().is_empty());
        assert!(s.set_contact_photo(99, Some(b"1")).is_err());

        assert!(s.photos_to_read(1).unwrap());
        s.set_photos_read(1).unwrap();
        assert!(!s.photos_to_read(1).unwrap());
        assert_eq!(s.message_start(1, 10).unwrap(), None);
    }
}
