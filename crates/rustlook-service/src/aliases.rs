// SPDX-License-Identifier: GPL-3.0-or-later
//! Which of an account's addresses a message goes out from.

use crate::{Error, Result, Service};
use rustlook_core::{Account, Address};
use rustlook_i18n::trf;

impl Service {
    /// The addresses the account can send from: the main one first, then its aliases. An alias
    /// without a name uses the account's.
    pub fn sender_addresses(&self, account_id: i64) -> Result<Vec<Address>> {
        let store = self.store();
        let account = store.account(account_id)?;
        let mut all = vec![account.address()];
        for alias in store.aliases(account_id)? {
            // The main address may have been changed to one of the aliases.
            if !alias.email.eq_ignore_ascii_case(&account.email) {
                let name = alias.name.or_else(|| Some(account.display_name.clone()));
                all.push(Address { name, ..alias });
            }
        }
        Ok(all)
    }

    /// The account's address with that email. Without `email`, the main one.
    pub(crate) fn sender(&self, account: &Account, email: Option<&str>) -> Result<Address> {
        let Some(email) = email else { return Ok(account.address()) };
        own(&self.sender_addresses(account.id)?, email).cloned().ok_or_else(|| {
            Error::Invalid(rustlook_core::Error::Invalid(trf!(
                "{email} is not an address of the account {account}",
                email = email,
                account = account.email
            )))
        })
    }

    /// Address to reply from: the one the original message was sent to (or from, if it is ours).
    /// `None` if we do not have the original or none of the account's addresses is in it.
    pub fn reply_sender(&self, account_id: i64, in_reply_to: &str) -> Result<Option<String>> {
        let addresses = self.sender_addresses(account_id)?;
        let store = self.store();
        for (id, _) in store.find_by_message_id(account_id, in_reply_to)? {
            let m = store.message(id)?;
            let mut involved = m.from.iter().chain(&m.to).chain(&m.cc);
            if let Some(a) = involved.find_map(|a| own(&addresses, &a.email)) {
                return Ok(Some(a.email.clone()));
            }
        }
        Ok(None)
    }
}

/// The one of `addresses` with that email, whatever the case.
pub(crate) fn own<'a>(addresses: &'a [Address], email: &str) -> Option<&'a Address> {
    addresses.iter().find(|a| a.email.eq_ignore_ascii_case(email))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlook_core::{FolderRole, NewAccount, Security, ServerConfig};
    use rustlook_secrets::MemorySecrets;
    use std::sync::Arc;

    fn address(name: Option<&str>, email: &str) -> Address {
        Address { name: name.map(Into::into), email: email.into() }
    }

    #[tokio::test]
    async fn sender_and_reply_address() {
        let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
        let server = ServerConfig {
            host: "localhost".into(),
            port: 993,
            security: Security::Tls,
            username: "ana".into(),
        };
        let new = NewAccount {
            display_name: "Ana".into(),
            email: "ana@example.com".into(),
            imap: server.clone(),
            smtp: server,
            auth: Default::default(),
            jmap: None,
        };
        let acc = svc.add_account(&new, "x").await.unwrap();
        let aliases =
            [address(Some("Ventas"), "ventas@example.com"), address(None, "info@example.com")];
        svc.store().set_aliases(acc.id, &aliases).unwrap();

        // The main one by default; without a name, the account's; never someone else's.
        let sender = |email| svc.sender(&acc, email);
        assert_eq!(sender(None).unwrap(), address(Some("Ana"), "ana@example.com"));
        let info = sender(Some("INFO@example.com")).unwrap();
        assert_eq!(info, address(Some("Ana"), "info@example.com"));
        assert_eq!(sender(Some("ventas@example.com")).unwrap(), aliases[0]);
        assert!(matches!(sender(Some("jefe@example.com")), Err(Error::Invalid(_))));

        let inbox =
            svc.store().upsert_folder(acc.id, "INBOX", "INBOX", Some(FolderRole::Inbox)).unwrap();
        for (uid, to) in [(1, "otro@example.org, Ventas@example.com"), (2, "lista@example.org")] {
            let raw =
                format!("From: pepe@example.org\r\nTo: {to}\r\nMessage-ID: <{uid}@x>\r\n\r\nx\r\n");
            let m = rustlook_mail::parse::parse_message(
                uid,
                Default::default(),
                0,
                None,
                raw.as_bytes(),
            );
            svc.store().upsert_message(inbox, &m).unwrap();
        }
        let reply = |id: &str| svc.reply_sender(acc.id, id).unwrap();
        assert_eq!(reply("<1@x>").as_deref(), Some("ventas@example.com"));
        assert_eq!(reply("<2@x>"), None);
        assert_eq!(reply("<3@x>"), None);
    }
}
