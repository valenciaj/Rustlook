// SPDX-License-Identifier: GPL-3.0-or-later
//! Read receipts (MDN, RFC 8098): the ones other people ask for and the ones that arrive.

use crate::Address;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What the recipient's program says it did with the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptKind {
    /// It was shown to the recipient.
    Displayed,
    /// It was deleted, perhaps without reading it.
    Deleted,
}

impl ReceiptKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Displayed => "displayed",
            Self::Deleted => "deleted",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Displayed, Self::Deleted].into_iter().find(|k| k.as_str() == s)
    }
}

/// Receipt that has arrived for a message of ours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    /// Who sent it.
    pub from: Address,
    pub kind: ReceiptKind,
    pub at: DateTime<Utc>,
}

/// What the user decided about a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptAnswer {
    Sent,
    Declined,
}

impl ReceiptAnswer {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Declined => "declined",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Sent, Self::Declined].into_iter().find(|a| a.as_str() == s)
    }
}

/// The sender of a received message asks for a read receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptRequest {
    /// Who would receive it.
    pub to: Vec<Address>,
    /// Some of those addresses are not the sender's.
    pub elsewhere: bool,
    /// `None` while the user has not decided.
    pub answer: Option<ReceiptAnswer>,
}

/// Everything about read receipts of one message.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipts {
    /// Received message whose sender asks for one.
    pub request: Option<ReceiptRequest>,
    /// Message of ours that asks for one.
    pub requested: bool,
    /// Those that have arrived for a message of ours, the oldest first.
    pub received: Vec<Receipt>,
}
