// SPDX-License-Identifier: GPL-3.0-or-later
//! Numbers given to the messages and states of the JMAP accounts.

use crate::{Result, Store};
use rusqlite::{OptionalExtension, params};

/// States kept even if no folder uses them: a sync in progress may still need them.
const RECENT_STATES: i64 = 100;

impl Store {
    /// UID of each message id. New ones get increasing numbers, in the order given.
    pub fn jmap_uids(&mut self, account_id: i64, ids: &[String]) -> Result<Vec<u32>> {
        let tx = self.conn.transaction()?;
        let mut out = Vec::with_capacity(ids.len());
        {
            let mut find =
                tx.prepare("SELECT uid FROM jmap_emails WHERE account_id = ?1 AND email_id = ?2")?;
            let mut add = tx.prepare(
                "INSERT INTO jmap_emails (account_id, uid, email_id)
                 VALUES (?1, (SELECT coalesce(max(uid), 0) + 1 FROM jmap_emails
                              WHERE account_id = ?1), ?2)
                 RETURNING uid",
            )?;
            for id in ids {
                let known = find.query_row(params![account_id, id], |r| r.get(0)).optional()?;
                out.push(match known {
                    Some(uid) => uid,
                    None => add.query_row(params![account_id, id], |r| r.get(0))?,
                });
            }
        }
        tx.commit()?;
        Ok(out)
    }

    /// Message ids of these UIDs; unknown ones are left out.
    pub fn jmap_ids(&self, account_id: i64, uids: &[u32]) -> Result<Vec<(u32, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT email_id FROM jmap_emails WHERE account_id = ?1 AND uid = ?2")?;
        let mut out = Vec::with_capacity(uids.len());
        for uid in uids {
            if let Some(id) = st.query_row(params![account_id, uid], |r| r.get(0)).optional()? {
                out.push((*uid, id));
            }
        }
        Ok(out)
    }

    /// Number of a state, always the same one.
    pub fn jmap_state_number(&self, account_id: i64, state: &str) -> Result<u64> {
        let known = self
            .conn
            .query_row(
                "SELECT number FROM jmap_states WHERE account_id = ?1 AND state = ?2",
                params![account_id, state],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        if let Some(n) = known {
            return Ok(n as u64);
        }
        self.conn.execute(
            "INSERT INTO jmap_states (account_id, state) VALUES (?1, ?2)",
            params![account_id, state],
        )?;
        let n = self.conn.last_insert_rowid();
        self.conn.execute(
            "DELETE FROM jmap_states WHERE account_id = ?1 AND number <= ?2
             AND number NOT IN (SELECT modseq FROM folders
                                WHERE account_id = ?1 AND modseq IS NOT NULL)",
            params![account_id, n - RECENT_STATES],
        )?;
        Ok(n as u64)
    }

    pub fn jmap_state(&self, account_id: i64, number: u64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT state FROM jmap_states WHERE account_id = ?1 AND number = ?2",
                params![account_id, number as i64],
                |r| r.get(0),
            )
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FolderSync;
    use rustlook_core::{JmapServer, NewAccount};

    fn account(store: &Store, email: &str) -> i64 {
        let new = NewAccount {
            display_name: "Ana".into(),
            email: email.into(),
            imap: Default::default(),
            smtp: Default::default(),
            auth: Default::default(),
            jmap: Some(JmapServer {
                url: "https://example.com".into(),
                username: "ana".into(),
                login: Default::default(),
            }),
        };
        let a = store.create_account(&new).unwrap();
        assert_eq!(a.jmap, new.jmap);
        a.id
    }

    #[test]
    fn numbers_do_not_change() {
        let mut s = Store::open_in_memory().unwrap();
        let (a, b) = (account(&s, "ana@example.com"), account(&s, "bea@example.com"));
        let ids = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(s.jmap_uids(a, &ids(&["x", "y"])).unwrap(), [1, 2]);
        assert_eq!(s.jmap_uids(a, &ids(&["z", "x"])).unwrap(), [3, 1]);
        assert_eq!(s.jmap_uids(b, &ids(&["x"])).unwrap(), [1]);
        assert_eq!(s.jmap_ids(a, &[3, 9]).unwrap(), [(3, "z".to_string())]);

        let first = s.jmap_state_number(a, "s0").unwrap();
        assert_eq!(s.jmap_state_number(a, "s0").unwrap(), first);
        assert_ne!(s.jmap_state_number(b, "s0").unwrap(), first);
        let unused = s.jmap_state_number(a, "unused").unwrap();
        let folder = s.upsert_folder(a, "INBOX", "Inbox", None).unwrap();
        let sync = FolderSync { modseq: Some(first), ..Default::default() };
        s.set_folder_sync_state(folder, sync).unwrap();
        for i in 0..=RECENT_STATES {
            s.jmap_state_number(a, &format!("n{i}")).unwrap();
        }
        assert_eq!(s.jmap_state(a, first).unwrap().as_deref(), Some("s0"), "in use");
        assert_eq!(s.jmap_state(a, unused).unwrap(), None);
        assert_eq!(s.jmap_state(b, first).unwrap(), None, "of another account");
    }
}
