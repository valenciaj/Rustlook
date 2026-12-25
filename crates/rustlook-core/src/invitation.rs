// SPDX-License-Identifier: GPL-3.0-or-later
//! Meeting invitations: what travels by mail as iTIP (RFC 5546) and what is kept of it.

use crate::Address;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What the invitation mail is for (METHOD).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvitationMethod {
    /// The organizer invites, or changes the meeting.
    Request,
    /// A guest answers.
    Reply,
    /// The organizer cancels the meeting, or withdraws the invitation.
    Cancel,
}

impl InvitationMethod {
    pub fn as_ical(self) -> &'static str {
        match self {
            Self::Request => "REQUEST",
            Self::Reply => "REPLY",
            Self::Cancel => "CANCEL",
        }
    }

    pub fn from_ical(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "REQUEST" => Some(Self::Request),
            "REPLY" => Some(Self::Reply),
            "CANCEL" => Some(Self::Cancel),
            _ => None,
        }
    }
}

/// Answer of a guest (PARTSTAT).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Attendance {
    #[default]
    NeedsAction,
    Accepted,
    Tentative,
    Declined,
}

impl Attendance {
    pub fn as_ical(self) -> &'static str {
        match self {
            Self::NeedsAction => "NEEDS-ACTION",
            Self::Accepted => "ACCEPTED",
            Self::Tentative => "TENTATIVE",
            Self::Declined => "DECLINED",
        }
    }

    pub fn from_ical(s: &str) -> Self {
        match s.trim().to_ascii_uppercase().as_str() {
            "ACCEPTED" => Self::Accepted,
            "TENTATIVE" => Self::Tentative,
            "DECLINED" => Self::Declined,
            _ => Self::NeedsAction,
        }
    }
}

/// Person invited to a meeting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guest {
    #[serde(flatten)]
    pub address: Address,
    #[serde(default)]
    pub status: Attendance,
}

/// Contents of an invitation mail. Times as in [`crate::NewEvent`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invitation {
    pub method: InvitationMethod,
    pub uid: String,
    /// Revision of the meeting: it grows when the organizer changes it.
    #[serde(default)]
    pub sequence: i64,
    /// When the sender wrote it (DTSTAMP).
    pub stamp: DateTime<Utc>,
    pub organizer: Option<Address>,
    #[serde(default)]
    pub guests: Vec<Guest>,
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub location: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default)]
    pub rrule: Option<String>,
    /// It is about a single day of a recurring meeting: the one that was due at this time.
    #[serde(default)]
    pub recurrence_id: Option<DateTime<Utc>>,
}

/// What can be done with a received invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvitationState {
    /// It can be answered (again, if there is already a `response`).
    Open,
    /// There is a newer version of the invitation.
    Outdated,
    /// The organizer cancelled the meeting.
    Cancelled,
    /// The account itself organizes the meeting (a copy in Sent, for example).
    Own,
    /// A guest's answer to a meeting of this account.
    Answer,
}

/// Invitation in a received message, with what is known about it here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivedInvitation {
    pub invitation: Invitation,
    pub state: InvitationState,
    /// What was answered from here, if anything.
    pub response: Option<Attendance>,
    /// The meeting has changed since it was answered.
    pub changed: bool,
    /// The event in the calendar, if it is there.
    pub event_id: Option<i64>,
}

/// Meeting organized from here: a calendar event with guests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meeting {
    pub event_id: i64,
    /// Account the invitations are sent from.
    pub account_id: i64,
    /// UID the guests know. The event's own one may change when it syncs with Microsoft 365.
    pub uid: String,
    pub sequence: i64,
    pub guests: Vec<Guest>,
}
