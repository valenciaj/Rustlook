// SPDX-License-Identifier: GPL-3.0-or-later
//! Webhooks: what is sent, and where, when something happens.

use crate::{Error, Result};
use chrono::{DateTime, Utc};
use rustlook_i18n::{msg, tr, trf};
use serde::{Deserialize, Serialize};

/// Kinds of events, in the order they are shown.
pub const WEBHOOK_GROUPS: [(&str, &[(&str, &str)]); 7] = [
    (
        msg!("Mail"),
        &[
            ("mail.received", msg!("New message in the inbox")),
            ("mail.sent", msg!("Message sent")),
            ("mail.send_failed", msg!("A message could not be sent")),
            ("mail.updated", msg!("Message read, starred or answered")),
            ("mail.returned", msg!("Snoozed message back")),
            ("mail.no_reply", msg!("Nobody replied in time")),
        ],
    ),
    (
        msg!("Calendar"),
        &[
            ("event.created", msg!("Event created")),
            ("event.updated", msg!("Event changed")),
            ("event.deleted", msg!("Event deleted")),
            ("event.reminder", msg!("Notice before an event")),
        ],
    ),
    (
        msg!("Tasks"),
        &[
            ("task.created", msg!("Task created")),
            ("task.updated", msg!("Task changed")),
            ("task.completed", msg!("Task completed")),
            ("task.deleted", msg!("Task deleted")),
            ("task.due", msg!("Task falling due")),
        ],
    ),
    (
        msg!("Contacts"),
        &[
            ("contact.created", msg!("Contact created")),
            ("contact.updated", msg!("Contact changed")),
            ("contact.deleted", msg!("Contact deleted")),
        ],
    ),
    (msg!("News"), &[("news.received", msg!("New item in a feed"))]),
    (
        msg!("Accounts"),
        &[
            ("account.added", msg!("Mail account added")),
            ("account.removed", msg!("Mail account removed")),
            ("sync.failed", msg!("An account stops syncing")),
            ("sync.recovered", msg!("An account syncs again")),
        ],
    ),
    (
        msg!("Application"),
        &[("app.started", msg!("Rustlook starts")), ("app.stopped", msg!("Rustlook quits"))],
    ),
];

fn known(event: &str) -> bool {
    WEBHOOK_GROUPS.iter().any(|(_, events)| events.iter().any(|(name, _)| *name == event))
}

/// How much is told about what happened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebhookDetail {
    /// Identifiers and dates only: no subjects, names or addresses.
    #[default]
    Minimal,
    /// Also subject, people, places...
    Summary,
    /// Also the text of messages, descriptions and notes.
    Full,
}

impl WebhookDetail {
    pub const ALL: [Self; 3] = [Self::Minimal, Self::Summary, Self::Full];

    pub fn label(self) -> &'static str {
        match self {
            Self::Minimal => tr("Minimum"),
            Self::Summary => tr("Names and subjects"),
            Self::Full => tr("Everything, with texts"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Summary => "summary",
            Self::Full => "full",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.as_str() == s)
    }
}

/// Accounts a webhook is limited to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebhookAccounts {
    /// Mail accounts, with the calendars and contacts linked to them.
    pub mail: Vec<i64>,
    /// CalDAV/CardDAV accounts.
    pub dav: Vec<i64>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewWebhook {
    #[serde(default)]
    pub name: String,
    pub url: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub events: Vec<String>,
    /// `None`: all of them, and what is only on this computer.
    #[serde(default)]
    pub accounts: Option<WebhookAccounts>,
    #[serde(default)]
    pub detail: WebhookDetail,
}

impl NewWebhook {
    /// Checks everything but the address, and tidies it up.
    pub fn checked(mut self) -> Result<Self> {
        self.name = self.name.trim().into();
        self.url = self.url.trim().into();
        if let Some(e) = self.events.iter().find(|e| !known(e)) {
            return Err(Error::Invalid(trf!("unknown event: {e}", e = e)));
        }
        self.events.sort();
        self.events.dedup();
        if self.events.is_empty() {
            return Err(Error::Invalid(tr("choose at least one event").into()));
        }
        if self.accounts.as_ref().is_some_and(|a| a.mail.is_empty() && a.dav.is_empty()) {
            return Err(Error::Invalid(tr("choose at least one account").into()));
        }
        if let Some(a) = &mut self.accounts {
            for ids in [&mut a.mail, &mut a.dav] {
                ids.sort();
                ids.dedup();
            }
        }
        Ok(self)
    }
}

/// How the last attempt to send something went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookAttempt {
    pub at: DateTime<Utc>,
    pub event: String,
    pub ok: bool,
    /// HTTP status, if the server answered.
    pub status: Option<u16>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Webhook {
    pub id: i64,
    #[serde(flatten)]
    pub webhook: NewWebhook,
    /// Events waiting to be sent.
    pub pending: i64,
    pub last_attempt: Option<WebhookAttempt>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_events_and_accounts() {
        let new = |events: &[&str]| NewWebhook {
            name: " n8n ".into(),
            url: " https://example.com/x ".into(),
            enabled: true,
            events: events.iter().map(|e| e.to_string()).collect(),
            accounts: None,
            detail: WebhookDetail::default(),
        };
        let ok = new(&["mail.sent", "app.started", "mail.sent"]).checked().unwrap();
        assert_eq!((ok.name.as_str(), ok.url.as_str()), ("n8n", "https://example.com/x"));
        assert_eq!(ok.events, ["app.started", "mail.sent"]);
        assert!(new(&[]).checked().is_err());
        assert!(new(&["mail.*"]).checked().is_err());
        let nobody = NewWebhook { accounts: Some(Default::default()), ..new(&["mail.sent"]) };
        assert!(nobody.checked().is_err());
    }
}
