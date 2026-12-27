// SPDX-License-Identifier: GPL-3.0-or-later
//! Local side of managing folders: what changes here once the server has accepted it.

use crate::{Error, Result, Store};
use rusqlite::params;

impl Store {
    /// A folder and its subfolders have changed path on the server. They keep their ids, and with
    /// them their messages and the rules that point to them. `renamed` is `(old, new)`.
    pub fn rename_folder_paths(
        &mut self,
        account_id: i64,
        renamed: &[(String, String)],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        for (old, new) in renamed {
            // The server has just accepted the name, so a local folder with it is a leftover.
            tx.execute(
                "DELETE FROM folders WHERE account_id = ?1 AND path = ?3
                 AND EXISTS (SELECT 1 FROM folders WHERE account_id = ?1 AND path = ?2)",
                params![account_id, old, new],
            )?;
            tx.execute(
                "UPDATE folders SET path = ?3 WHERE account_id = ?1 AND path = ?2",
                params![account_id, old, new],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Deletes the local copy of a folder, with its messages and the rules that move to it.
    pub fn delete_folder(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM folders WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::*;

    #[test]
    fn renaming_keeps_the_ids() {
        let mut s = Store::open_in_memory().unwrap();
        let server = ServerConfig {
            host: "mail.example.com".into(),
            port: 993,
            security: Security::Tls,
            username: "ana".into(),
        };
        let account = NewAccount {
            auth: AuthMethod::Password,
            display_name: "Ana".into(),
            email: "ana@example.com".into(),
            imap: server.clone(),
            smtp: server,
            jmap: None,
        };
        let a = s.create_account(&account).unwrap().id;
        let id = s.upsert_folder(a, "Work", "Work", None).unwrap();
        let child = s.upsert_folder(a, "Work/2026", "2026", None).unwrap();
        let stale = s.upsert_folder(a, "Job", "Job", None).unwrap();
        s.rename_folder_paths(
            a,
            &[("Work".into(), "Job".into()), ("Work/2026".into(), "Job/2026".into())],
        )
        .unwrap();
        assert_eq!(s.folder(id).unwrap().path, "Job");
        assert_eq!(s.folder(child).unwrap().path, "Job/2026");
        assert!(matches!(s.folder(stale), Err(Error::NotFound)));

        s.delete_folder(id).unwrap();
        assert!(matches!(s.delete_folder(id), Err(Error::NotFound)));
        assert!(s.folder(child).is_ok());
    }
}
