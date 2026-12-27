// SPDX-License-Identifier: GPL-3.0-or-later
//! Notification rules.

use crate::{Error, Result, Store};
use rusqlite::params;
use rustlook_core::{
    NewNotificationRule, NotificationAction, NotificationKind, NotificationRule, Priority,
};
use rustlook_i18n::tr;

impl Store {
    /// In the order in which they are tried.
    pub fn notification_rules(&self) -> Result<Vec<NotificationRule>> {
        let mut st = self.conn.prepare(
            "SELECT id, kind, action, account_id, folder_id, sender, priority, calendar_id,
                feed_id, enabled
             FROM notification_rules ORDER BY position, id",
        )?;
        let rows = st.query_map([], |r| {
            let texts: (String, String, Option<String>) = (r.get(1)?, r.get(2)?, r.get(6)?);
            let rule = NewNotificationRule {
                account_id: r.get(3)?,
                folder_id: r.get(4)?,
                sender: r.get(5)?,
                calendar_id: r.get(7)?,
                feed_id: r.get(8)?,
                ..Default::default()
            };
            Ok((NotificationRule { id: r.get(0)?, rule, enabled: r.get(9)? }, texts))
        })?;
        rows.map(|r| {
            let (mut rule, (kind, action, priority)) = r?;
            rule.rule.kind = NotificationKind::parse(&kind).ok_or(Error::Corrupt(kind))?;
            rule.rule.action = NotificationAction::parse(&action).ok_or(Error::Corrupt(action))?;
            rule.rule.priority = match priority {
                Some(p) => Some(Priority::parse(&p).ok_or(Error::Corrupt(p))?),
                None => None,
            };
            Ok(rule)
        })
        .collect()
    }

    fn notification_rule(&self, id: i64) -> Result<NotificationRule> {
        self.notification_rules()?.into_iter().find(|r| r.id == id).ok_or(Error::NotFound)
    }

    /// Adds a rule after the others.
    pub fn add_notification_rule(&self, r: &NewNotificationRule) -> Result<NotificationRule> {
        r.validate().map_err(|e| match e {
            rustlook_core::Error::Invalid(m) | rustlook_core::Error::NotFound(m) => {
                Error::Invalid(m)
            }
        })?;
        // What they point to must exist: otherwise the database would only say "constraint".
        if let Some(a) = r.account_id {
            self.account(a)?;
        }
        if let Some(f) = r.folder_id {
            let folder = self.folder(f)?;
            if r.account_id.is_some_and(|a| a != folder.account_id) {
                return Err(Error::Invalid(
                    tr("the folder does not belong to that account").into(),
                ));
            }
        }
        if let Some(c) = r.calendar_id {
            self.calendar(c)?;
        }
        if let Some(f) = r.feed_id {
            self.feed(f)?;
        }
        self.conn.execute(
            "INSERT INTO notification_rules (position, kind, action, account_id, folder_id, sender,
                priority, calendar_id, feed_id)
             VALUES ((SELECT COALESCE(MAX(position) + 1, 0) FROM notification_rules),
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                r.kind.as_str(),
                r.action.as_str(),
                r.account_id,
                r.folder_id,
                r.sender.trim(),
                r.priority.map(Priority::as_str),
                r.calendar_id,
                r.feed_id
            ],
        )?;
        self.notification_rule(self.conn.last_insert_rowid())
    }

    pub fn set_notification_rule_enabled(&self, id: i64, enabled: bool) -> Result<()> {
        match self.conn.execute(
            "UPDATE notification_rules SET enabled = ?2 WHERE id = ?1",
            params![id, enabled],
        )? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// Moves a rule to the place `position` of the list (0: the first one).
    pub fn move_notification_rule(&self, id: i64, position: usize) -> Result<()> {
        let mut ids: Vec<i64> = self.notification_rules()?.iter().map(|r| r.id).collect();
        let from = ids.iter().position(|i| *i == id).ok_or(Error::NotFound)?;
        ids.remove(from);
        ids.insert(position.min(ids.len()), id);
        let tx = self.conn.unchecked_transaction()?;
        for (i, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE notification_rules SET position = ?2 WHERE id = ?1",
                params![id, i as i64],
            )?;
        }
        Ok(tx.commit()?)
    }

    pub fn delete_notification_rule(&self, id: i64) -> Result<()> {
        match self.conn.execute("DELETE FROM notification_rules WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlook_core::{FolderRole, NewAccount, Security, ServerConfig};

    fn account(s: &Store, email: &str) -> i64 {
        let server = ServerConfig {
            host: "mail.example.com".into(),
            port: 993,
            security: Security::Tls,
            username: email.into(),
        };
        let new = NewAccount {
            auth: Default::default(),
            display_name: String::new(),
            email: email.into(),
            imap: server.clone(),
            smtp: server,
            jmap: None,
        };
        s.create_account(&new).unwrap().id
    }

    #[test]
    fn order_and_changes() {
        let s = Store::open_in_memory().unwrap();
        let add = |sender: &str| {
            let r = NewNotificationRule {
                sender: sender.into(),
                action: NotificationAction::Urgent,
                priority: Some(Priority::High),
                ..Default::default()
            };
            let saved = s.add_notification_rule(&r).unwrap();
            assert_eq!((saved.rule, saved.enabled), (r, true));
            saved.id
        };
        let (a, b, c) = (add("a"), add("b"), add("c"));
        let ids = || s.notification_rules().unwrap().iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(), [a, b, c]);
        s.move_notification_rule(c, 0).unwrap();
        assert_eq!(ids(), [c, a, b]);
        s.move_notification_rule(c, 99).unwrap();
        assert_eq!(ids(), [a, b, c]);
        s.set_notification_rule_enabled(b, false).unwrap();
        assert!(!s.notification_rules().unwrap()[1].enabled);
        s.delete_notification_rule(b).unwrap();
        assert_eq!(ids(), [a, c]);
        assert_eq!(ids().last(), Some(&c));
        assert!(matches!(s.delete_notification_rule(b), Err(Error::NotFound)));
        assert!(matches!(s.move_notification_rule(b, 0), Err(Error::NotFound)));
        assert!(matches!(s.set_notification_rule_enabled(b, true), Err(Error::NotFound)));
    }

    #[test]
    fn what_they_point_to() {
        let s = Store::open_in_memory().unwrap();
        let (ana, luis) = (account(&s, "ana@example.com"), account(&s, "luis@example.com"));
        let inbox = s.upsert_folder(ana, "INBOX", "INBOX", Some(FolderRole::Inbox)).unwrap();
        let rule = |account, folder| NewNotificationRule {
            account_id: Some(account),
            folder_id: Some(folder),
            ..Default::default()
        };
        assert!(matches!(s.add_notification_rule(&rule(luis, inbox)), Err(Error::Invalid(_))));
        assert!(matches!(s.add_notification_rule(&rule(ana, 99)), Err(Error::NotFound)));
        let misplaced = NewNotificationRule { kind: NotificationKind::News, ..rule(ana, inbox) };
        assert!(matches!(s.add_notification_rule(&misplaced), Err(Error::Invalid(_))));
        s.add_notification_rule(&rule(ana, inbox)).unwrap();
        s.delete_account(ana).unwrap();
        assert!(s.notification_rules().unwrap().is_empty());
    }
}
