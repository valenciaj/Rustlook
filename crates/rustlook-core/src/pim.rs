// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendar and contacts (Phase 4). They follow the shape of iCalendar (RFC 5545) and vCard
//! (RFC 6350) so they can be synced with CalDAV/CardDAV, Google and Microsoft.

use chrono::{DateTime, Utc};
use rustlook_i18n::{tr, trf};
use serde::{Deserialize, Serialize};

/// Calendar. Without `account_id` it is local (this computer only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Calendar {
    pub id: i64,
    #[serde(flatten)]
    pub calendar: NewCalendar,
    /// CalDAV account it syncs with, if any.
    #[serde(default)]
    pub dav_account_id: Option<i64>,
    /// Accepts events (VEVENT).
    #[serde(default = "yes")]
    pub events: bool,
    /// Accepts tasks (VTODO). Google and Microsoft do not store them in the calendar.
    #[serde(default = "yes")]
    pub tasks: bool,
}

fn yes() -> bool {
    true
}

/// Task list: a calendar that accepts tasks, with how many it has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskList {
    #[serde(flatten)]
    pub calendar: Calendar,
    /// Tasks neither completed nor cancelled.
    pub open: u32,
    pub total: u32,
    /// Percentage done of the whole list: the average of its main tasks.
    #[serde(default)]
    pub progress: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewCalendar {
    pub name: String,
    /// Colour as `#rrggbb`.
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub account_id: Option<i64>,
    /// URL of the remote collection (CalDAV) or calendar id in Google/Microsoft.
    #[serde(default)]
    pub remote_id: Option<String>,
}

/// Event. Times are in UTC; an all-day event uses 00:00 UTC and an exclusive `end` (like
/// DTEND with VALUE=DATE).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: i64,
    #[serde(flatten)]
    pub event: NewEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewEvent {
    pub calendar_id: i64,
    /// iCalendar UID; generated if left empty.
    #[serde(default)]
    pub uid: String,
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub location: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    #[serde(default)]
    pub all_day: bool,
    /// RFC 5545 recurrence rule without the `RRULE:` prefix (e.g. `FREQ=WEEKLY`).
    #[serde(default)]
    pub rrule: Option<String>,
    /// When to notify.
    #[serde(default)]
    pub reminder: crate::Reminder,
}

impl NewEvent {
    pub fn validate(&self) -> crate::Result<()> {
        let invalid = |m: &str| Err(crate::Error::Invalid(m.into()));
        if self.summary.trim().is_empty() {
            return invalid(tr("the event needs a title"));
        }
        if self.end < self.start {
            return invalid(tr("the event ends before it starts"));
        }
        if let Some(r) = &self.rrule
            && !r.trim().to_ascii_uppercase().starts_with("FREQ=")
            && !r.to_ascii_uppercase().contains(";FREQ=")
        {
            return invalid(tr("the recurrence must include FREQ="));
        }
        if !self.reminder.is_valid() {
            return invalid(tr("the notice can be at most four weeks away from the event"));
        }
        Ok(())
    }
}

/// One occurrence of an event in the agenda (recurring ones appear several times).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occurrence {
    pub event: Event,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

/// CalDAV/CardDAV account (Nextcloud, Radicale, iCloud, Fastmail...). The password lives in
/// the keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DavAccount {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub username: String,
    /// Last successful sync (RFC 3339).
    #[serde(default)]
    pub last_sync: Option<String>,
    /// OAuth mail account whose token is used (Google); without it, password.
    #[serde(default)]
    pub mail_account_id: Option<i64>,
}

/// Address book. Without `account_id` it is local.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressBook {
    pub id: i64,
    pub name: String,
    /// CardDAV account it syncs with, if any.
    #[serde(default)]
    pub dav_account_id: Option<i64>,
    #[serde(default)]
    pub account_id: Option<i64>,
    #[serde(default)]
    pub remote_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    pub id: i64,
    #[serde(flatten)]
    pub contact: NewContact,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewContact {
    pub address_book_id: i64,
    /// vCard UID; generated if left empty.
    #[serde(default)]
    pub uid: String,
    pub full_name: String,
    #[serde(default)]
    pub emails: Vec<String>,
    #[serde(default)]
    pub phones: Vec<String>,
    #[serde(default)]
    pub organization: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub custom: Vec<CustomField>,
}

/// Something about a contact that has no field of its own, with the name the user gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CustomField {
    pub label: String,
    #[serde(default)]
    pub value: String,
}

impl NewContact {
    pub fn validate(&self) -> crate::Result<()> {
        if self.full_name.trim().is_empty() && self.emails.iter().all(|e| e.trim().is_empty()) {
            return Err(crate::Error::Invalid(tr("the contact needs a name or email").into()));
        }
        if let Some(e) = self.emails.iter().find(|e| !e.trim().is_empty() && !e.contains('@')) {
            return Err(crate::Error::Invalid(trf!("invalid email: {e}", e = e)));
        }
        if self.custom.iter().any(|f| f.label.trim().is_empty() && !f.value.trim().is_empty()) {
            return Err(crate::Error::Invalid(tr("a custom field needs a name").into()));
        }
        Ok(())
    }
}

/// Status of a task (STATUS of a VTODO).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    NeedsAction,
    InProcess,
    Completed,
    Cancelled,
}

impl TaskStatus {
    /// iCalendar value (`NEEDS-ACTION`, `IN-PROCESS`...).
    pub fn as_ical(self) -> &'static str {
        match self {
            Self::NeedsAction => "NEEDS-ACTION",
            Self::InProcess => "IN-PROCESS",
            Self::Completed => "COMPLETED",
            Self::Cancelled => "CANCELLED",
        }
    }

    pub fn from_ical(s: &str) -> Self {
        match s.trim().to_ascii_uppercase().as_str() {
            "IN-PROCESS" => Self::InProcess,
            "COMPLETED" => Self::Completed,
            "CANCELLED" => Self::Cancelled,
            _ => Self::NeedsAction,
        }
    }

    /// Neither completed nor cancelled.
    pub fn is_open(self) -> bool {
        matches!(self, Self::NeedsAction | Self::InProcess)
    }
}

/// To-do task (VTODO). It lives in a calendar, as in CalDAV.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: i64,
    #[serde(flatten)]
    pub task: NewTask,
    #[serde(flatten)]
    pub state: crate::TaskState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTask {
    pub calendar_id: i64,
    /// iCalendar UID; generated if left empty.
    #[serde(default)]
    pub uid: String,
    pub summary: String,
    #[serde(default)]
    pub description: String,
    /// Due date in UTC. With `all_day`, only the day counts (00:00 UTC).
    #[serde(default)]
    pub due: Option<DateTime<Utc>>,
    #[serde(default)]
    pub all_day: bool,
    /// iCalendar priority: 0 none, 1 the highest, 9 the lowest.
    #[serde(default)]
    pub priority: u8,
    #[serde(default)]
    pub status: TaskStatus,
    /// Percentage done (0-100).
    #[serde(default)]
    pub percent: u8,
    /// When it was finished (set by Rustlook when marking it as completed, if missing).
    #[serde(default)]
    pub completed: Option<DateTime<Utc>>,
    /// UID of the task this one is a subtask of (RELATED-TO), in the same list.
    #[serde(default)]
    pub parent_uid: Option<String>,
    /// UIDs of the tasks to finish before this one (RELATED-TO;RELTYPE=DEPENDS-ON, RFC 9253), in
    /// the same list.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Labels (CATEGORIES). They take the colour of the mail label with the same name.
    #[serde(default)]
    pub labels: Vec<String>,
}

impl NewTask {
    pub fn has_label(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.labels.iter().any(|l| l.to_lowercase() == name)
    }

    pub fn validate(&self) -> crate::Result<()> {
        let invalid = |m: &str| Err(crate::Error::Invalid(m.into()));
        if self.summary.trim().is_empty() {
            return invalid(tr("the task needs a title"));
        }
        if self.priority > 9 {
            return invalid(tr("the priority goes from 0 to 9"));
        }
        if self.percent > 100 {
            return invalid(tr("the percentage goes from 0 to 100"));
        }
        Ok(())
    }

    /// Adjusts the fields that depend on the status: completed → 100 % and completion date; open
    /// → no completion date. Also cleans up the labels and the relations.
    pub fn normalized(mut self, now: DateTime<Utc>) -> Self {
        let mut labels: Vec<String> = Vec::new();
        for l in &self.labels {
            let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
            if !l.is_empty() && !labels.iter().any(|x| x.to_lowercase() == l.to_lowercase()) {
                labels.push(l);
            }
        }
        self.labels = labels;
        self.parent_uid =
            self.parent_uid.map(|p| p.trim().into()).filter(|p: &String| !p.is_empty());
        let mut deps: Vec<String> = Vec::new();
        for d in self.depends_on.iter().map(|d| d.trim()).filter(|d| !d.is_empty()) {
            if !deps.iter().any(|x| x == d) {
                deps.push(d.into());
            }
        }
        self.depends_on = deps;
        if self.status == TaskStatus::Completed {
            self.percent = 100;
            self.completed.get_or_insert(now);
        } else {
            self.completed = None;
            if self.percent == 100 && self.status.is_open() {
                self.percent = 99;
            }
        }
        self
    }

    /// Overdue at `now` (open and past its due date). All-day tasks fall due at the end of their
    /// day.
    pub fn overdue(&self, now: DateTime<Utc>) -> bool {
        let Some(due) = self.due else { return false };
        let limit = if self.all_day { due + chrono::Duration::days(1) } else { due };
        self.status.is_open() && limit <= now
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn ev() -> NewEvent {
        NewEvent {
            calendar_id: 1,
            uid: String::new(),
            summary: "Reunión".into(),
            description: String::new(),
            location: String::new(),
            start: Utc.with_ymd_and_hms(2026, 12, 18, 9, 0, 0).unwrap(),
            end: Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap(),
            all_day: false,
            rrule: None,
            reminder: Default::default(),
        }
    }

    #[test]
    fn event_validation() {
        assert!(ev().validate().is_ok());
        assert!(NewEvent { summary: " ".into(), ..ev() }.validate().is_err());
        let e = ev();
        assert!(NewEvent { end: e.start - chrono::Duration::hours(1), ..e }.validate().is_err());
        assert!(NewEvent { rrule: Some("FREQ=WEEKLY;BYDAY=MO".into()), ..ev() }.validate().is_ok());
        assert!(
            NewEvent { rrule: Some("INTERVAL=2;FREQ=DAILY".into()), ..ev() }.validate().is_ok()
        );
        assert!(NewEvent { rrule: Some("cada lunes".into()), ..ev() }.validate().is_err());
    }

    #[test]
    fn contact_validation() {
        let c = NewContact { address_book_id: 1, full_name: "Pepe".into(), ..Default::default() };
        assert!(c.validate().is_ok());
        let only_mail =
            NewContact { full_name: "".into(), emails: vec!["p@x.es".into()], ..c.clone() };
        assert!(only_mail.validate().is_ok());
        assert!(NewContact { full_name: "".into(), ..c.clone() }.validate().is_err());
        assert!(NewContact { emails: vec!["pepe".into()], ..c }.validate().is_err());
    }

    #[test]
    fn task_rules() {
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 12, 0, 0).unwrap();
        let t = NewTask { calendar_id: 1, summary: "Comprar pan".into(), ..Default::default() };
        assert!(t.validate().is_ok());
        assert!(NewTask { summary: " ".into(), ..t.clone() }.validate().is_err());
        assert!(NewTask { priority: 10, ..t.clone() }.validate().is_err());

        let done = NewTask { status: TaskStatus::Completed, ..t.clone() }.normalized(now);
        assert_eq!((done.percent, done.completed), (100, Some(now)));
        let reopened = NewTask { status: TaskStatus::NeedsAction, ..done }.normalized(now);
        assert_eq!((reopened.percent, reopened.completed), (99, None));

        let today = Utc.with_ymd_and_hms(2026, 12, 19, 0, 0, 0).unwrap();
        let day = NewTask { due: Some(today), all_day: true, ..t.clone() };
        assert!(!day.overdue(now));
        assert!(day.overdue(now + chrono::Duration::days(1)));
        assert!(NewTask { due: Some(now), ..t.clone() }.overdue(now));
        assert!(!NewTask { due: Some(now), status: TaskStatus::Cancelled, ..t }.overdue(now));
        assert_eq!(TaskStatus::from_ical("in-process"), TaskStatus::InProcess);
        assert_eq!(TaskStatus::from_ical("raro"), TaskStatus::NeedsAction);
    }
}
