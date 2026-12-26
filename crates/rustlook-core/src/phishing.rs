// SPDX-License-Identifier: GPL-3.0-or-later
//! Signs that a message may be phishing or that its sender is forged.

use serde::{Deserialize, Serialize};

/// How serious the warning is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhishingLevel {
    /// Something does not add up, but it also happens in legitimate mail.
    Caution,
    /// Legitimate mail does not do this.
    Danger,
}

/// One reason to distrust a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhishingReason {
    /// The receiving server could not confirm that the message comes from `domain`.
    SenderNotVerified { domain: String },
    /// The sender's name contains an address that is not the real one.
    NameShowsOtherAddress { shown: String, actual: String },
    /// The name is that of one of the user's contacts, but the address is not.
    ContactOtherAddress { name: String, actual: String },
    /// The sender's domain is written to look like `imitates`.
    LookalikeSender { domain: String, imitates: String },
    /// A link goes to a domain written to look like `imitates`.
    LookalikeLink { domain: String, imitates: String },
    /// The text of a link shows one site and opens another.
    MisleadingLink { shown: String, actual: String },
    /// A link goes to a bare IP address instead of a named site.
    LinkToIp { host: String },
    /// The message has a form that asks for a password.
    PasswordForm,
    /// Replies go to another domain. Only given together with some other reason.
    ReplyElsewhere { address: String },
}

/// Why a message is suspicious. `reasons` is never empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhishingReport {
    pub level: PhishingLevel,
    pub reasons: Vec<PhishingReason>,
}
