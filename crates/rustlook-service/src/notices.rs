// SPDX-License-Identifier: GPL-3.0-or-later
//! What to notify about: the switches of the settings, and the notification rules on top.

use crate::{Result, Service};
use chrono::{DateTime, Utc};
use rustlook_core::{
    Address, FeedRefresh, FolderRole, NewMessage, NotificationAction, NotificationKind,
    NotificationRule, NotificationSource, Priority, Task, notification_action,
};
use std::collections::HashSet;

/// Something to notify about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice<T> {
    pub item: T,
    /// A rule asks for it to be shown as urgent.
    pub urgent: bool,
}

/// New message to notify about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailNotice {
    pub message_id: i64,
    pub from: Option<Address>,
    pub subject: String,
    pub date: DateTime<Utc>,
    pub urgent: bool,
}

/// New feed items to notify about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NewsNotice {
    pub normal: u32,
    pub urgent: u32,
}

/// One copy of a new message.
struct Arrival {
    id: i64,
    folder_id: i64,
    message_id: Option<String>,
    from: Option<Address>,
    subject: String,
    date: DateTime<Utc>,
    priority: Priority,
}

/// What a sync brings, to decide at the end: the same message can arrive in several folders
/// (Gmail), and the rules or the junk filter can take it away.
#[derive(Default)]
pub(crate) struct Arrivals {
    list: Vec<Arrival>,
    downloaded: HashSet<i64>,
    /// Message-IDs of those that are no longer in a folder: they may have moved to another one.
    gone: HashSet<String>,
}

impl Arrivals {
    pub(crate) fn gone(&mut self, message_id: Option<String>) {
        self.gone.extend(message_id);
    }

    /// `notify`: it is new mail, not what the folder already had.
    pub(crate) fn add(&mut self, id: i64, folder_id: i64, m: &NewMessage, notify: bool) {
        self.downloaded.insert(id);
        if notify && !m.flags.seen && !m.flags.draft {
            self.list.push(Arrival {
                id,
                folder_id,
                message_id: m.message_id.clone(),
                from: m.from.clone(),
                subject: m.subject.clone(),
                date: m.date,
                priority: m.raw.as_deref().map(rustlook_mail::parse::priority).unwrap_or_default(),
            });
        }
    }
}

/// Mail in these folders gives no notification unless a rule names the folder.
fn is_set_aside(role: Option<FolderRole>) -> bool {
    !matches!(role, None | Some(FolderRole::Inbox))
}

impl Service {
    /// Rules that are on for that kind of notification.
    pub(crate) fn active_notification_rules(
        &self,
        kind: NotificationKind,
    ) -> Result<Vec<NotificationRule>> {
        let mut rules = self.store().notification_rules()?;
        rules.retain(|r| r.enabled && r.rule.kind == kind);
        Ok(rules)
    }

    /// The user is moving this message: its new copy is not new mail.
    pub(crate) fn no_notice(&self, id: i64) -> Result<()> {
        let message_id = self.store().message_id_header(id)?;
        self.noticed.lock().unwrap_or_else(|e| e.into_inner()).extend(message_id);
        Ok(())
    }

    /// New messages to notify about, the newest first.
    pub(crate) fn mail_notices(
        &self,
        account_id: i64,
        arrivals: Arrivals,
    ) -> Result<Vec<MailNotice>> {
        let mut notices = Vec::new();
        if arrivals.list.is_empty() {
            return Ok(notices);
        }
        let enabled = self.settings().notifications.enabled;
        let rules = self.active_notification_rules(NotificationKind::Mail)?;
        let store = self.store();
        let mut noticed = self.noticed.lock().unwrap_or_else(|e| e.into_inner());
        let folders = store.folders(account_id)?;
        let role = |id| folders.iter().find(|f| f.id == id).and_then(|f| f.role);

        // Copies of each message that are still there and unread after the rules.
        let mut messages: Vec<Vec<Arrival>> = Vec::new();
        for a in arrivals.list {
            match store.message(a.id) {
                Ok(m) if !m.flags.seen => {}
                Ok(_) | Err(rustlook_store::Error::NotFound) => continue,
                Err(e) => return Err(e.into()),
            }
            let same = |copies: &&mut Vec<Arrival>| {
                a.message_id.is_some() && copies[0].message_id == a.message_id
            };
            match messages.iter_mut().find(same) {
                Some(copies) => copies.push(a),
                None => messages.push(vec![a]),
            }
        }
        for copies in messages {
            let first = &copies[0];
            if let Some(id) = &first.message_id {
                let known = store.find_by_message_id(account_id, id)?;
                if known.iter().any(|(id, _)| !arrivals.downloaded.contains(id))
                    || arrivals.gone.contains(id)
                    || !noticed.insert(id.clone())
                {
                    continue;
                }
            }
            let source = NotificationSource {
                account_id: Some(account_id),
                folder_ids: copies.iter().map(|a| a.folder_id).collect(),
                set_aside: copies.iter().all(|a| is_set_aside(role(a.folder_id))),
                sender: first.from.as_ref().map(Address::to_string).unwrap_or_default(),
                priority: first.priority,
                ..Default::default()
            };
            let action = notification_action(&rules, &source, enabled);
            if action != NotificationAction::Mute {
                notices.push(MailNotice {
                    message_id: first.id,
                    from: first.from.clone(),
                    subject: first.subject.clone(),
                    date: first.date,
                    urgent: action == NotificationAction::Urgent,
                });
            }
        }
        notices.sort_by_key(|n| std::cmp::Reverse(n.date));
        Ok(notices)
    }

    /// Of the tasks due in `(after, until]`, those to notify about.
    pub fn task_notices(
        &self,
        after: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<Notice<Task>>> {
        let enabled = self.settings().tasks.notify_due;
        let rules = self.active_notification_rules(NotificationKind::Task)?;
        if !enabled && rules.is_empty() {
            return Ok(Vec::new());
        }
        let mut notices = Vec::new();
        for t in self.tasks_coming_due(after, until)? {
            let source = NotificationSource {
                kind: NotificationKind::Task,
                calendar_id: Some(t.task.calendar_id),
                priority: Priority::from_ical(t.task.priority),
                ..Default::default()
            };
            let action = notification_action(&rules, &source, enabled);
            if action != NotificationAction::Mute {
                notices.push(Notice { item: t, urgent: action == NotificationAction::Urgent });
            }
        }
        Ok(notices)
    }

    /// How many of the new items to notify about.
    pub fn news_notice(&self, checked: &[FeedRefresh]) -> Result<NewsNotice> {
        let enabled = self.settings().feeds.notify;
        let rules = self.active_notification_rules(NotificationKind::News)?;
        let mut notice = NewsNotice::default();
        for r in checked.iter().filter(|r| r.new_items > 0) {
            let source = NotificationSource {
                kind: NotificationKind::News,
                feed_id: Some(r.feed_id),
                ..Default::default()
            };
            match notification_action(&rules, &source, enabled) {
                NotificationAction::Notify => notice.normal += r.new_items,
                NotificationAction::Urgent => notice.urgent += r.new_items,
                NotificationAction::Mute => {}
            }
        }
        Ok(notice)
    }
}

#[cfg(test)]
#[path = "notices_tests.rs"]
mod tests;
