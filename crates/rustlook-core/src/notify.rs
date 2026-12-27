// SPDX-License-Identifier: GPL-3.0-or-later
//! Notification rules: exceptions to what the switches of Preferences → Notifications say.

use rustlook_i18n::tr;
use serde::{Deserialize, Serialize};

/// What a notification is about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationKind {
    /// New mail.
    #[default]
    Mail,
    /// Notice before an event of the calendar.
    Event,
    /// Task falling due.
    Task,
    /// New items in a feed.
    News,
}

impl NotificationKind {
    pub const ALL: [NotificationKind; 4] = [
        NotificationKind::Mail,
        NotificationKind::Event,
        NotificationKind::Task,
        NotificationKind::News,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NotificationKind::Mail => tr("New mail"),
            NotificationKind::Event => tr("Calendar events"),
            NotificationKind::Task => tr("Tasks due"),
            NotificationKind::News => tr("News"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            NotificationKind::Mail => "mail",
            NotificationKind::Event => "event",
            NotificationKind::Task => "task",
            NotificationKind::News => "news",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// Priority that the sender gave to a message, or that of a task.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    High,
    #[default]
    Normal,
    Low,
}

impl Priority {
    pub const ALL: [Priority; 3] = [Priority::High, Priority::Normal, Priority::Low];

    pub fn label(self) -> &'static str {
        match self {
            Priority::High => tr("High"),
            Priority::Normal => "Normal",
            Priority::Low => tr("Low"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Priority::High => "high",
            Priority::Normal => "normal",
            Priority::Low => "low",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == s)
    }

    /// iCalendar priority (RFC 5545 §3.8.1.9): 1-4 high, 6-9 low; 5 and 0 (none) are normal.
    pub fn from_ical(n: u8) -> Self {
        match n {
            1..=4 => Priority::High,
            6..=9 => Priority::Low,
            _ => Priority::Normal,
        }
    }
}

/// What to do with a notification.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationAction {
    #[default]
    Notify,
    /// Marked as urgent for the desktop, and shown even with the window in front.
    Urgent,
    /// No notification.
    Mute,
}

impl NotificationAction {
    pub const ALL: [NotificationAction; 3] =
        [NotificationAction::Notify, NotificationAction::Urgent, NotificationAction::Mute];

    pub fn label(self) -> &'static str {
        match self {
            NotificationAction::Notify => tr("Notify"),
            NotificationAction::Urgent => tr("Notify as urgent"),
            NotificationAction::Mute => tr("Do not notify"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            NotificationAction::Notify => "notify",
            NotificationAction::Urgent => "urgent",
            NotificationAction::Mute => "mute",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == s)
    }
}

/// Exception for some notifications of one kind. The conditions given must all hold; without
/// any, it applies to every notification of that kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewNotificationRule {
    pub kind: NotificationKind,
    pub action: NotificationAction,
    /// Mail: account that receives it.
    #[serde(default)]
    pub account_id: Option<i64>,
    /// Mail: folder it arrives in.
    #[serde(default)]
    pub folder_id: Option<i64>,
    /// Mail: text in the name or address of the sender (case-insensitive). Empty: anyone.
    #[serde(default)]
    pub sender: String,
    /// Mail and tasks.
    #[serde(default)]
    pub priority: Option<Priority>,
    /// Events and tasks: calendar they are in.
    #[serde(default)]
    pub calendar_id: Option<i64>,
    /// News.
    #[serde(default)]
    pub feed_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationRule {
    pub id: i64,
    #[serde(flatten)]
    pub rule: NewNotificationRule,
    pub enabled: bool,
}

/// What is about to be notified.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotificationSource {
    pub kind: NotificationKind,
    pub account_id: Option<i64>,
    /// Folders with a copy of the message.
    pub folder_ids: Vec<i64>,
    /// The message is only in folders that do not notify on their own (Sent, Junk…): only the
    /// rules that name one of them count.
    pub set_aside: bool,
    /// Name and address.
    pub sender: String,
    pub priority: Priority,
    pub calendar_id: Option<i64>,
    pub feed_id: Option<i64>,
}

impl NewNotificationRule {
    pub fn validate(&self) -> crate::Result<()> {
        use NotificationKind::*;
        let mail_only =
            self.account_id.is_some() || self.folder_id.is_some() || !self.sender.trim().is_empty();
        let misplaced = (mail_only && self.kind != Mail)
            || (self.priority.is_some() && !matches!(self.kind, Mail | Task))
            || (self.calendar_id.is_some() && !matches!(self.kind, Event | Task))
            || (self.feed_id.is_some() && self.kind != News);
        if misplaced {
            return Err(crate::Error::Invalid(
                tr("that condition does not apply to this kind of notification").into(),
            ));
        }
        Ok(())
    }

    pub fn matches(&self, s: &NotificationSource) -> bool {
        fn is(wanted: Option<i64>, id: Option<i64>) -> bool {
            wanted.is_none() || wanted == id
        }
        let sender = self.sender.trim().to_lowercase();
        self.kind == s.kind
            && is(self.account_id, s.account_id)
            && is(self.calendar_id, s.calendar_id)
            && is(self.feed_id, s.feed_id)
            && self.folder_id.map_or(!s.set_aside, |f| s.folder_ids.contains(&f))
            && self.priority.is_none_or(|p| p == s.priority)
            && s.sender.to_lowercase().contains(&sender)
    }
}

/// The first active rule that matches decides; if there is none, `default` (whether the switch
/// for that kind is on).
pub fn notification_action(
    rules: &[NotificationRule],
    source: &NotificationSource,
    default: bool,
) -> NotificationAction {
    match rules.iter().find(|r| r.enabled && r.rule.matches(source)) {
        Some(r) => r.rule.action,
        None if default && !source.set_aside => NotificationAction::Notify,
        None => NotificationAction::Mute,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NotificationAction::*;

    fn rules(list: &[NewNotificationRule]) -> Vec<NotificationRule> {
        let rule = |(i, r): (usize, &NewNotificationRule)| NotificationRule {
            id: i as i64,
            rule: r.clone(),
            enabled: true,
        };
        list.iter().enumerate().map(rule).collect()
    }

    fn mail() -> NotificationSource {
        NotificationSource {
            account_id: Some(1),
            folder_ids: vec![10],
            sender: "Marta Vidal <marta@example.com>".into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_first_match_wins_over_the_switch() {
        let mut r = rules(&[
            NewNotificationRule { action: Urgent, sender: " MARTA ".into(), ..Default::default() },
            NewNotificationRule { action: Mute, account_id: Some(1), ..Default::default() },
        ]);
        assert_eq!(notification_action(&r, &mail(), false), Urgent);
        r[0].enabled = false;
        assert_eq!(notification_action(&r, &mail(), true), Mute);
        let other = NotificationSource { account_id: Some(2), ..mail() };
        assert_eq!(notification_action(&r, &other, true), Notify);
        assert_eq!(notification_action(&r, &other, false), Mute);
        // Of another kind.
        let task = NotificationSource { kind: NotificationKind::Task, ..Default::default() };
        assert_eq!(notification_action(&r, &task, true), Notify);
    }

    #[test]
    fn every_condition_must_hold() {
        let r = rules(&[NewNotificationRule {
            action: Urgent,
            folder_id: Some(10),
            priority: Some(Priority::High),
            ..Default::default()
        }]);
        assert_eq!(notification_action(&r, &mail(), true), Notify);
        let high = NotificationSource { priority: Priority::High, ..mail() };
        assert_eq!(notification_action(&r, &high, true), Urgent);
        let elsewhere = NotificationSource { folder_ids: vec![11, 12], ..high };
        assert_eq!(notification_action(&r, &elsewhere, true), Notify);
    }

    #[test]
    fn folders_set_aside_need_a_rule_of_their_own() {
        let junk = NotificationSource { folder_ids: vec![20], set_aside: true, ..mail() };
        let sender = NewNotificationRule { sender: "marta".into(), ..Default::default() };
        let folder = NewNotificationRule { folder_id: Some(20), ..Default::default() };
        assert_eq!(notification_action(&[], &junk, true), Mute);
        assert_eq!(notification_action(&rules(&[sender]), &junk, true), Mute);
        assert_eq!(notification_action(&rules(&[folder]), &junk, false), Notify);
    }

    #[test]
    fn conditions_that_do_not_apply() {
        use NotificationKind::*;
        let ok = |r: NewNotificationRule| r.validate().is_ok();
        let new = |kind| NewNotificationRule { kind, ..Default::default() };
        for kind in NotificationKind::ALL {
            assert!(ok(new(kind)));
            assert_eq!(
                ok(NewNotificationRule { priority: Some(Priority::Low), ..new(kind) }),
                matches!(kind, Mail | Task)
            );
            assert_eq!(ok(NewNotificationRule { sender: "a".into(), ..new(kind) }), kind == Mail);
            assert_eq!(ok(NewNotificationRule { feed_id: Some(1), ..new(kind) }), kind == News);
            assert_eq!(
                ok(NewNotificationRule { calendar_id: Some(1), ..new(kind) }),
                matches!(kind, Event | Task)
            );
        }
    }

    #[test]
    fn ical_priorities() {
        assert_eq!([0, 1, 5, 9].map(Priority::from_ical), {
            use Priority::*;
            [Normal, High, Normal, Low]
        });
    }
}
