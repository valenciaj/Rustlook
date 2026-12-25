// SPDX-License-Identifier: GPL-3.0-or-later
//! Extra sender addresses of each account.

use crate::{Error, Result, Store};
use rusqlite::params;
use rustlook_core::{Address, check_aliases};

impl Store {
    pub fn aliases(&self, account_id: i64) -> Result<Vec<Address>> {
        self.account(account_id)?;
        let mut st = self.conn.prepare(
            "SELECT name, email FROM account_aliases WHERE account_id = ?1 ORDER BY position",
        )?;
        let rows =
            st.query_map([account_id], |r| Ok(Address { name: r.get(0)?, email: r.get(1)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Replaces all the aliases of the account.
    pub fn set_aliases(&self, account_id: i64, aliases: &[Address]) -> Result<()> {
        let account = self.account(account_id)?;
        let aliases = check_aliases(&account.email, aliases).map_err(|e| match e {
            rustlook_core::Error::Invalid(m) | rustlook_core::Error::NotFound(m) => {
                Error::Invalid(m)
            }
        })?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM account_aliases WHERE account_id = ?1", [account_id])?;
        for (i, a) in aliases.iter().enumerate() {
            tx.execute(
                "INSERT INTO account_aliases (account_id, email, name, position)
                 VALUES (?1, ?2, ?3, ?4)",
                params![account_id, a.email, a.name, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
