// SPDX-License-Identifier: GPL-3.0-or-later
//! Contact groups: write the name of the group as a recipient and it goes to all its members.

use crate::model::split_addresses;
use crate::{Address, Error, Result, parse_address_list};
use rustlook_i18n::{tr, trf};
use serde::{Deserialize, Serialize};

/// Characters that mean something in a recipients field.
const RESERVED: [char; 6] = [',', ';', '<', '>', '"', '@'];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactGroup {
    pub id: i64,
    #[serde(flatten)]
    pub group: NewContactGroup,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewContactGroup {
    pub name: String,
    #[serde(default)]
    pub members: Vec<GroupMember>,
}

/// Someone in a group: a contact, or an address that is not in the address book.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMember {
    /// The name comes from the contact, and the address too if the contact no longer has `email`.
    #[serde(default)]
    pub contact_id: Option<i64>,
    #[serde(default)]
    pub name: Option<String>,
    /// With a contact, empty means its first address.
    #[serde(default)]
    pub email: String,
}

impl GroupMember {
    pub fn address(&self) -> Address {
        Address { name: self.name.clone(), email: self.email.clone() }
    }
}

impl NewContactGroup {
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Error::Invalid(tr("the group needs a name").into()));
        }
        if self.name.contains(RESERVED) || self.name.contains(char::is_control) {
            return Err(Error::Invalid(
                tr("the name of a group cannot have commas, semicolons, quotes, @, < or >").into(),
            ));
        }
        for m in self.members.iter().filter(|m| m.contact_id.is_none()) {
            let email = m.email.trim();
            // One plain address: neither empty nor a list nor "Name <address>".
            let valid = parse_address_list(email)
                .is_ok_and(|l| matches!(l.as_slice(), [a] if a.email == email));
            if !valid {
                return Err(Error::Invalid(trf!("invalid email: {e}", e = email)));
            }
        }
        Ok(())
    }

    /// Does `text` name this group? Case does not matter.
    pub fn is_named(&self, text: &str) -> bool {
        self.name.trim().to_lowercase() == text.trim().to_lowercase()
    }
}

/// Like [`parse_address_list`], but the name of a group stands for its members. Nobody appears
/// twice because of being in several groups.
pub fn parse_recipients(input: &str, groups: &[ContactGroup]) -> Result<Vec<Address>> {
    let mut out: Vec<Address> = Vec::new();
    for part in split_addresses(input) {
        let Some(group) = groups.iter().find(|g| g.group.is_named(part)) else {
            out.extend(parse_address_list(part)?);
            continue;
        };
        if group.group.members.is_empty() {
            return Err(Error::Invalid(trf!("the group {} is empty", group.group.name)));
        }
        out.extend(group.group.members.iter().map(GroupMember::address));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|a| seen.insert(a.email.to_lowercase()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, emails: &[&str]) -> ContactGroup {
        let members = emails
            .iter()
            .map(|e| GroupMember { email: e.to_string(), ..Default::default() })
            .collect();
        ContactGroup { id: 1, group: NewContactGroup { name: name.into(), members } }
    }

    #[test]
    fn group_names_become_their_members() {
        let groups = [group("Familia Ruiz", &["ana@x.es", "luis@x.es"]), group("Nadie", &[])];
        let emails = |s: &str| -> Vec<String> {
            parse_recipients(s, &groups).unwrap().into_iter().map(|a| a.email).collect()
        };
        assert_eq!(emails("familia ruiz, "), ["ana@x.es", "luis@x.es"]);
        assert_eq!(
            emails("Eva <eva@y.es>; Familia Ruiz, LUIS@x.es"),
            ["eva@y.es", "ana@x.es", "luis@x.es"]
        );
        assert!(emails("").is_empty());
        assert!(parse_recipients("Nadie", &groups).is_err());
        assert!(parse_recipients("Familia", &groups).is_err());
    }

    #[test]
    fn validates_name_and_addresses() {
        assert!(group("Equipo", &["a@x.es"]).group.validate().is_ok());
        assert!(group("Equipo", &[]).group.validate().is_ok());
        for name in ["", "  ", "a, b", "a@b", "a <b>"] {
            assert!(group(name, &[]).group.validate().is_err(), "{name}");
        }
        for email in ["", "nada", "a@x.es, b@x.es", "Ana <a@x.es>"] {
            assert!(group("Equipo", &[email]).group.validate().is_err(), "{email}");
        }
    }
}
