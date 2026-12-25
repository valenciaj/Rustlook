// SPDX-License-Identifier: GPL-3.0-or-later
//! Aliases: extra addresses an account can send from.

use crate::{Account, Address, Error, Result, parse_address_list};
use rustlook_i18n::{tr, trf};

impl Account {
    /// The account's main address, as it goes in "From".
    pub fn address(&self) -> Address {
        Address { name: Some(self.display_name.clone()), email: self.email.clone() }
    }
}

/// Reads one alias written as `address` or `Name <address>`.
pub fn parse_alias(text: &str) -> Result<Address> {
    let mut list = parse_address_list(text)?;
    match (list.pop(), list.is_empty()) {
        (Some(alias), true) => Ok(alias),
        _ => Err(Error::Invalid(tr("write a single address for each alias").into())),
    }
}

/// Checks the aliases of the account whose main address is `main` and tidies them up: without
/// surrounding spaces or empty names.
pub fn check_aliases(main: &str, aliases: &[Address]) -> Result<Vec<Address>> {
    let mut out: Vec<Address> = Vec::new();
    for a in aliases {
        let email = parse_alias(&a.email)?.email;
        let taken = std::iter::once(main).chain(out.iter().map(|o| o.email.as_str()));
        if taken.into_iter().any(|t| t.eq_ignore_ascii_case(&email)) {
            return Err(Error::Invalid(trf!("the address {email} is repeated", email = email)));
        }
        let name = a.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
        out.push(Address { name: name.map(str::to_string), email });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_one_address() {
        let a = parse_alias(" Ventas <ventas@example.com> ").unwrap();
        assert_eq!((a.name.as_deref(), a.email.as_str()), (Some("Ventas"), "ventas@example.com"));
        assert!(parse_alias("a@example.com, b@example.com").is_err());
        assert!(parse_alias("").is_err());
        assert!(parse_alias("ventas").is_err());
    }

    #[test]
    fn rejects_repeated_addresses() {
        let a = |email: &str| Address { name: Some(" ".into()), email: email.into() };
        let ok = check_aliases("ana@example.com", &[a("ventas@example.com ")]).unwrap();
        assert_eq!(ok, [Address { name: None, email: "ventas@example.com".into() }]);
        assert!(check_aliases("ana@example.com", &[a("Ana@example.com")]).is_err());
        assert!(
            check_aliases("ana@example.com", &[a("v@example.com"), a("V@example.com")]).is_err()
        );
    }
}
