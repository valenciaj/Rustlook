// SPDX-License-Identifier: GPL-3.0-or-later
//! Duplicate contacts: finding, telling apart and merging them. Also the categories in use.

use crate::{Error, Result, Store};
use rusqlite::params;
use rustlook_core::{Contact, DuplicateSet, Merged, NewContact, find_duplicates, merge_contacts};
use rustlook_i18n::tr;
use std::collections::HashSet;

impl Store {
    pub fn duplicate_contacts(&self) -> Result<Vec<DuplicateSet>> {
        let mut st = self.conn.prepare("SELECT a, b FROM contacts_different")?;
        let different = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<HashSet<(i64, i64)>>>()?;
        let contacts = self.search_contacts("", i64::MAX as usize)?;
        Ok(find_duplicates(&contacts, &different))
    }

    /// These contacts are all different people: they are not proposed together again.
    pub fn mark_contacts_different(&self, ids: &[i64]) -> Result<()> {
        let ids = self.several(ids)?;
        let tx = self.conn.unchecked_transaction()?;
        for (i, &x) in ids.iter().enumerate() {
            for &y in &ids[i + 1..] {
                tx.execute(
                    "INSERT OR IGNORE INTO contacts_different (a, b) VALUES (?1, ?2)",
                    params![x.min(y), x.max(y)],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The ids without repetitions: at least two, and they all exist.
    fn several(&self, ids: &[i64]) -> Result<Vec<i64>> {
        let mut seen = HashSet::new();
        let ids: Vec<i64> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        if ids.len() < 2 {
            return Err(Error::Invalid(tr("choose at least two contacts").into()));
        }
        for id in &ids {
            self.contact(*id)?;
        }
        Ok(ids)
    }

    /// What merging these contacts would give. The first one is kept.
    pub fn preview_merge(&self, ids: &[i64]) -> Result<Merged> {
        let contacts = self
            .several(ids)?
            .into_iter()
            .map(|id| Ok(self.contact(id)?.contact))
            .collect::<Result<Vec<NewContact>>>()?;
        Ok(merge_contacts(&contacts[0], &contacts[1..]))
    }

    /// Merges them into the first one and deletes the others, also on their servers at the next
    /// sync. The groups they were in now have the first one.
    pub fn merge_contacts(&self, ids: &[i64]) -> Result<Contact> {
        let ids = self.several(ids)?;
        let merged = self.preview_merge(&ids)?;
        let (keep, others) = (ids[0], &ids[1..]);
        let tx = self.conn.unchecked_transaction()?;
        self.update_contact(keep, &merged.contact)?;
        for &id in others {
            tx.execute(
                "UPDATE contact_group_members SET contact_id = ?1 WHERE contact_id = ?2",
                [keep, id],
            )?;
            // The picture of the first one that has any.
            tx.execute(
                "INSERT OR IGNORE INTO contact_photos (contact_id, data)
                 SELECT ?1, data FROM contact_photos WHERE contact_id = ?2",
                [keep, id],
            )?;
            self.delete_contact(id)?;
        }
        // If they shared an address, the group had it twice.
        tx.execute(
            "DELETE FROM contact_group_members WHERE contact_id = ?1 AND EXISTS (
                 SELECT 1 FROM contact_group_members m
                 WHERE m.group_id = contact_group_members.group_id AND m.contact_id = ?1
                   AND lower(m.email) = lower(contact_group_members.email)
                   AND m.position < contact_group_members.position)",
            [keep],
        )?;
        tx.commit()?;
        self.contact(keep)
    }

    /// Categories in use, in alphabetical order.
    pub fn contact_categories(&self) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT DISTINCT categories FROM contacts WHERE categories <> ''")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        let mut all: Vec<String> = Vec::new();
        for r in rows {
            all.extend(r?.lines().map(str::to_string));
        }
        all.sort_by_key(|c| c.to_lowercase());
        all.dedup_by_key(|c| c.to_lowercase());
        Ok(all)
    }

    /// `false` if the server has not been asked for the categories of this contact yet.
    pub fn contact_categories_known(&self, id: i64) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT categories IS NOT NULL FROM contacts WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?)
    }

    /// Are there contacts in this address book whose categories have not been read?
    pub fn categories_to_read(&self, address_book_id: i64) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM contacts
                            WHERE address_book_id = ?1 AND categories IS NULL)",
            [address_book_id],
            |r| r.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlook_core::{CustomField, GroupMember, NewContactGroup};

    fn add(s: &Store, name: &str, emails: &[&str], categories: &[&str]) -> i64 {
        let list = |v: &[&str]| v.iter().map(|e| e.to_string()).collect();
        let c = NewContact {
            address_book_id: s.address_books().unwrap()[0].id,
            full_name: name.into(),
            emails: list(emails),
            categories: list(categories),
            ..Default::default()
        };
        s.add_contact(&c).unwrap().id
    }

    #[test]
    fn categories_and_custom_fields() {
        let s = Store::open_in_memory().unwrap();
        let id = add(&s, "Ana", &[], &[" Trabajo ", "", "amigos", "TRABAJO"]);
        add(&s, "Luis", &[], &["Amigos"]);
        let mut c = s.contact(id).unwrap().contact;
        assert_eq!(c.categories, ["Trabajo", "amigos"]);
        assert_eq!(s.contact_categories().unwrap().len(), 2);
        assert_eq!(s.search_contacts("amigos", 10).unwrap().len(), 2);
        let field = |l: &str, v: &str| CustomField { label: l.into(), value: v.into() };
        c.custom = vec![field(" Talla ", "M; o L\nmejor M"), field("Vacío", " ")];
        let c = s.update_contact(id, &c).unwrap().contact;
        assert_eq!(c.custom, [field("Talla", "M; o L\nmejor M")]);
        let bad = NewContact { custom: vec![field("", "x")], ..c };
        assert!(matches!(s.update_contact(id, &bad), Err(Error::Invalid(_))));
    }

    #[test]
    fn merge_keeps_the_groups_and_deletes_the_rest() {
        let s = Store::open_in_memory().unwrap();
        let ana = add(&s, "Ana Ruiz", &["ana@x.es"], &["Amigos"]);
        let copy = add(&s, "ana ruiz", &["ANA@x.es", "ana@work.es"], &["Trabajo"]);
        let eva = add(&s, "Eva", &["eva@x.es"], &[]);
        // The copy is on a server: deleting it here has to reach it.
        s.conn
            .execute("UPDATE contacts SET href = 'https://h/c.vcf' WHERE id = ?1", [copy])
            .unwrap();
        let m = |id, email: &str| GroupMember {
            contact_id: Some(id),
            email: email.into(),
            ..Default::default()
        };
        let group = |name: &str, members| NewContactGroup { name: name.into(), members };
        let both =
            s.add_contact_group(&group("A", vec![m(eva, ""), m(copy, "ana@work.es")])).unwrap();
        s.conn
            .execute_batch(&format!(
                "INSERT INTO contact_group_members VALUES ({0}, 7, {ana}, NULL, 'ana@x.es');
                 INSERT INTO contact_group_members VALUES ({0}, 8, {copy}, NULL, 'ANA@x.es');",
                both.id
            ))
            .unwrap();

        assert_eq!(s.duplicate_contacts().unwrap()[0].contact_ids, [ana, copy]);
        assert_eq!(s.preview_merge(&[ana, copy]).unwrap().discarded, ["ana ruiz"]);
        assert!(s.contact(copy).is_ok(), "the preview changes nothing");
        assert!(matches!(s.merge_contacts(&[ana, ana]), Err(Error::Invalid(_))));
        assert!(matches!(s.merge_contacts(&[ana, 999]), Err(Error::NotFound)));

        let c = s.merge_contacts(&[ana, copy]).unwrap().contact;
        assert_eq!(c.emails, ["ana@x.es", "ana@work.es"]);
        assert_eq!(c.categories, ["Amigos", "Trabajo"]);
        assert!(matches!(s.contact(copy), Err(Error::NotFound)));
        assert_eq!(
            s.tombstones(crate::DavCollection::AddressBook, c.address_book_id).unwrap().len(),
            1
        );
        let members = s.contact_group(both.id).unwrap().group.members;
        let emails: Vec<_> = members.iter().map(|m| m.email.as_str()).collect();
        assert_eq!(emails, ["eva@x.es", "ana@work.es", "ana@x.es"]);
        assert!(members[1..].iter().all(|m| m.contact_id == Some(ana)));
        assert!(s.duplicate_contacts().unwrap().is_empty());
    }

    #[test]
    fn different_people_are_not_proposed_again() {
        let s = Store::open_in_memory().unwrap();
        let a = add(&s, "Ana", &["casa@x.es"], &[]);
        let b = add(&s, "Luis", &["casa@x.es"], &[]);
        assert_eq!(s.duplicate_contacts().unwrap().len(), 1);
        s.mark_contacts_different(&[b, a]).unwrap();
        assert!(s.duplicate_contacts().unwrap().is_empty());
        s.delete_contact(a).unwrap();
    }
}
