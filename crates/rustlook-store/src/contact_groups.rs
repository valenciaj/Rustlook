// SPDX-License-Identifier: GPL-3.0-or-later
//! Contact groups and their members.

use crate::pim::invalid;
use crate::{Error, Result, Store};
use rusqlite::params;
use rustlook_core::{Address, ContactGroup, GroupMember, NewContactGroup};
use rustlook_i18n::trf;
use std::collections::HashSet;

impl Store {
    /// All the groups, by name.
    pub fn contact_groups(&self) -> Result<Vec<ContactGroup>> {
        let mut st = self
            .conn
            .prepare("SELECT id, name FROM contact_groups ORDER BY name COLLATE NOCASE")?;
        let rows = st.query_map([], |r| {
            let group = NewContactGroup { name: r.get(1)?, members: Vec::new() };
            Ok(ContactGroup { id: r.get(0)?, group })
        })?;
        let mut groups = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        for g in &mut groups {
            g.group.members = self.members(g.id)?;
        }
        Ok(groups)
    }

    pub fn contact_group(&self, id: i64) -> Result<ContactGroup> {
        self.contact_groups()?.into_iter().find(|g| g.id == id).ok_or(Error::NotFound)
    }

    /// Members with the contact's current name and address. A contact left without addresses
    /// does not appear.
    fn members(&self, group_id: i64) -> Result<Vec<GroupMember>> {
        let mut st = self.conn.prepare_cached(
            "SELECT m.contact_id, m.name, m.email, c.full_name, c.emails
             FROM contact_group_members m LEFT JOIN contacts c ON c.id = m.contact_id
             WHERE m.group_id = ?1 ORDER BY m.position",
        )?;
        let rows = st.query_map([group_id], |r| {
            let (contact_id, email): (Option<i64>, String) = (r.get(0)?, r.get(2)?);
            if contact_id.is_none() {
                return Ok(Some(GroupMember { contact_id, name: r.get(1)?, email }));
            }
            let (name, emails): (String, String) = (r.get(3)?, r.get(4)?);
            Ok(current_email(emails.lines(), &email).map(|email| GroupMember {
                contact_id,
                name: Some(name).filter(|n| !n.is_empty()),
                email,
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().flatten().collect())
    }

    pub fn add_contact_group(&self, g: &NewContactGroup) -> Result<ContactGroup> {
        self.save_contact_group(None, g)
    }

    /// Changes the name and replaces the members.
    pub fn update_contact_group(&self, id: i64, g: &NewContactGroup) -> Result<ContactGroup> {
        self.contact_group(id)?;
        self.save_contact_group(Some(id), g)
    }

    fn save_contact_group(&self, id: Option<i64>, g: &NewContactGroup) -> Result<ContactGroup> {
        g.validate().map_err(invalid)?;
        let name = g.name.trim();
        if self.contact_groups()?.iter().any(|o| Some(o.id) != id && o.group.is_named(name)) {
            return Err(Error::Conflict(trf!("group {name}", name = name)));
        }
        let mut members = Vec::new();
        let mut seen = HashSet::new();
        for m in &g.members {
            let email = match m.contact_id {
                Some(id) => {
                    let c = self.contact(id)?.contact;
                    current_email(c.emails.iter().map(String::as_str), m.email.trim()).ok_or_else(
                        || Error::Invalid(trf!("{name} has no email address", name = c.full_name)),
                    )?
                }
                None => m.email.trim().to_string(),
            };
            if seen.insert(email.to_lowercase()) {
                members.push((m, email));
            }
        }
        let tx = self.conn.unchecked_transaction()?;
        let id = match id {
            Some(id) => {
                tx.execute("UPDATE contact_groups SET name = ?2 WHERE id = ?1", params![id, name])?;
                tx.execute("DELETE FROM contact_group_members WHERE group_id = ?1", [id])?;
                id
            }
            None => {
                tx.execute("INSERT INTO contact_groups (name) VALUES (?1)", [name])?;
                tx.last_insert_rowid()
            }
        };
        for (i, (m, email)) in members.iter().enumerate() {
            let name = m.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
            tx.execute(
                "INSERT INTO contact_group_members (group_id, position, contact_id, name, email)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, i as i64, m.contact_id, name, email],
            )?;
        }
        tx.commit()?;
        self.contact_group(id)
    }

    pub fn delete_contact_group(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM contact_groups WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// The member that an address stands for: its contact, if there is one.
    pub fn group_member(&self, a: &Address) -> Result<GroupMember> {
        // At most a few contacts contain a whole address.
        let contact = self
            .search_contacts(&a.email, 50)?
            .into_iter()
            .find(|c| c.contact.emails.iter().any(|e| e.eq_ignore_ascii_case(&a.email)));
        let name = match &contact {
            Some(c) => Some(c.contact.full_name.clone()).filter(|n| !n.is_empty()),
            None => a.name.clone(),
        };
        Ok(GroupMember { contact_id: contact.map(|c| c.id), name, email: a.email.clone() })
    }
}

/// `email` if the contact still has it; otherwise its first address.
fn current_email<'a>(mut emails: impl Iterator<Item = &'a str>, email: &str) -> Option<String> {
    let first = emails.next()?;
    let same = std::iter::once(first).chain(emails).find(|e| e.eq_ignore_ascii_case(email));
    Some(same.unwrap_or(first).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlook_core::{NewContact, parse_recipients};

    fn contact(s: &Store, name: &str, emails: &[&str]) -> (i64, NewContact) {
        let c = NewContact {
            address_book_id: s.address_books().unwrap()[0].id,
            full_name: name.into(),
            emails: emails.iter().map(|e| e.to_string()).collect(),
            ..Default::default()
        };
        (s.add_contact(&c).unwrap().id, c)
    }

    fn member(contact_id: Option<i64>, email: &str) -> GroupMember {
        GroupMember { contact_id, name: None, email: email.into() }
    }

    #[test]
    fn members_follow_their_contact() {
        let s = Store::open_in_memory().unwrap();
        let (ana, mut card) = contact(&s, "Ana", &["ana@casa.es", "ana@work.es"]);
        let (luis, _) = contact(&s, "Luis", &["luis@x.es"]);
        let new = NewContactGroup {
            name: " Equipo ".into(),
            members: vec![
                member(Some(ana), "ana@work.es"),
                member(Some(luis), ""),
                member(None, "eva@y.es"),
                member(None, "EVA@y.es"),
            ],
        };
        let g = s.add_contact_group(&new).unwrap();
        assert_eq!(g.group.name, "Equipo");
        let to = |s: &Store| -> Vec<String> {
            let list = parse_recipients("equipo", &s.contact_groups().unwrap()).unwrap();
            list.iter().map(Address::to_string).collect()
        };
        assert_eq!(to(&s), ["Ana <ana@work.es>", "Luis <luis@x.es>", "eva@y.es"]);

        // The contact changes: name and address are the current ones.
        card.full_name = "Ana Ruiz".into();
        card.emails = vec!["ana@new.es".into()];
        s.update_contact(ana, &card).unwrap();
        assert_eq!(to(&s), ["Ana Ruiz <ana@new.es>", "Luis <luis@x.es>", "eva@y.es"]);
        // Without addresses it receives nothing, and once deleted it leaves the group.
        card.emails.clear();
        s.update_contact(ana, &card).unwrap();
        s.delete_contact(luis).unwrap();
        assert_eq!(to(&s), ["eva@y.es"]);
        assert!(matches!(
            s.update_contact_group(
                g.id,
                &NewContactGroup { name: "x".into(), members: vec![member(Some(ana), "")] }
            ),
            Err(Error::Invalid(_))
        ));
    }

    #[test]
    fn names_are_unique_and_groups_can_be_changed() {
        let s = Store::open_in_memory().unwrap();
        let named = |n: &str| NewContactGroup { name: n.into(), members: vec![] };
        let a = s.add_contact_group(&named("Ámbito")).unwrap();
        assert!(matches!(s.add_contact_group(&named("ámbito")), Err(Error::Conflict(_))));
        // Changing the case of its own name is fine.
        assert_eq!(s.update_contact_group(a.id, &named("ÁMBITO")).unwrap().group.name, "ÁMBITO");
        s.delete_contact_group(a.id).unwrap();
        assert!(matches!(s.delete_contact_group(a.id), Err(Error::NotFound)));
        assert!(matches!(s.update_contact_group(a.id, &named("b")), Err(Error::NotFound)));
    }

    #[test]
    fn finds_the_contact_of_an_address() {
        let s = Store::open_in_memory().unwrap();
        contact(&s, "Mariana", &["mariana@x.es"]);
        let (ana, _) = contact(&s, "Zoe Ana", &["ana@x.es"]);
        let find = |email: &str| {
            s.group_member(&Address { name: Some("Otra".into()), email: email.into() }).unwrap()
        };
        let m = find("Ana@x.es");
        assert_eq!((m.contact_id, m.name.as_deref()), (Some(ana), Some("Zoe Ana")));
        let m = find("no@x.es");
        assert_eq!((m.contact_id, m.name.as_deref()), (None, Some("Otra")));
    }
}
