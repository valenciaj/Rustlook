// SPDX-License-Identifier: GPL-3.0-or-later
//! Detects phishing and forged senders. Everything is worked out on the computer: nothing is
//! looked up or sent anywhere.
//!
//! Warnings that appear in good mail end up being ignored, so what legitimate newsletters also
//! do (click trackers, a different Reply-To) is exempted or only counts next to other signs.

mod auth;
mod domains;
mod links;
mod list;

pub use list::DangerousList;

use domains::{lookalike, registrable};
use rustlook_core::{PhishingLevel, PhishingReason, PhishingReport};

/// Does the link leave the sender's own site? Unknown senders and links that are not web pages do
/// not count.
pub fn leaves_site(sender: &str, link: &url::Url) -> bool {
    let Some(from) = domain_of(sender).map(str::to_lowercase) else { return false };
    let Some(host) = link.host_str().filter(|_| matches!(link.scheme(), "http" | "https")) else {
        return false;
    };
    // Internal networks have names without a known ending.
    let site = |h: &str| registrable(h).unwrap_or_else(|| h.to_string());
    site(&from) != site(host)
}

/// Reasons shown at most: a message full of bad links does not need them all.
const MAX_REASONS: usize = 6;

/// What is looked at in a message.
#[derive(Debug, Clone, Default)]
pub struct Input<'a> {
    pub from_name: Option<&'a str>,
    pub from_email: Option<&'a str>,
    /// Raw message, if it is stored; only its headers are read.
    pub raw: Option<&'a [u8]>,
    pub text: Option<&'a str>,
    pub html: Option<&'a str>,
}

/// What the user knows and trusts.
#[derive(Debug, Clone, Default)]
pub struct Known<'a> {
    /// The user's own addresses.
    pub own: &'a [String],
    /// Contacts: name and addresses.
    pub contacts: &'a [(String, Vec<String>)],
    /// IMAP server of the account: it says whose `Authentication-Results` to believe.
    pub imap_host: &'a str,
}

/// Examines a message. `None` if there is nothing suspicious.
pub fn check(m: &Input, known: &Known) -> Option<PhishingReport> {
    use PhishingLevel::{Caution, Danger};
    let mut found: Vec<(PhishingLevel, PhishingReason)> = Vec::new();
    let mut add = |level, reason| {
        if !found.iter().any(|(_, r)| *r == reason) {
            found.push((level, reason));
        }
    };

    let headers = m.raw.map(|raw| auth::read(raw, known.imap_host)).unwrap_or_default();
    let from = m.from_email.map(|e| e.trim().to_lowercase()).unwrap_or_default();
    let from_host = domain_of(&from).unwrap_or_default();
    let from_domain = registrable(from_host);
    let known_domains: Vec<String> = known
        .own
        .iter()
        .chain(known.contacts.iter().flat_map(|(_, emails)| emails))
        .filter_map(|e| registrable(domain_of(e)?))
        .collect();

    let not_verified = headers.verdict == auth::Verdict::Fail;
    if not_verified && !from_host.is_empty() {
        let level = if headers.strict { Danger } else { Caution };
        add(level, PhishingReason::SenderNotVerified { domain: clean(from_host) });
    }
    if let Some(imitates) = lookalike(from_host, &known_domains) {
        add(Danger, PhishingReason::LookalikeSender { domain: clean(from_host), imitates });
    }

    let name = m.from_name.unwrap_or_default();
    if !from.is_empty() {
        let own = known.own.iter().any(|e| e.eq_ignore_ascii_case(&from));
        if let Some(shown) = address_in(name) {
            let friend = own || has_address(known.contacts, &from);
            if !friend && domain_of(&shown).and_then(registrable) != from_domain {
                // Mailing lists rewrite the sender as "ana@example.com via List".
                let list = name.to_lowercase().contains(" via ");
                add(
                    if list { Caution } else { Danger },
                    PhishingReason::NameShowsOtherAddress { shown, actual: clean(&from) },
                );
            }
        } else if !own && let Some(contact) = impersonated(name, &from, known.contacts) {
            add(
                Caution,
                PhishingReason::ContactOtherAddress { name: contact, actual: clean(&from) },
            );
        }
    }

    let page = match m.html {
        Some(h) if !h.trim().is_empty() => links::from_html(h),
        _ => links::from_text(m.text.unwrap_or_default()),
    };
    if page.password_form {
        add(Danger, PhishingReason::PasswordForm);
    }
    for link in &page.links {
        let host = link.target.host_str().unwrap_or_default();
        if let Some(ip) = domains::public_ip(&link.target) {
            add(Caution, PhishingReason::LinkToIp { host: ip });
        }
        if let Some(imitates) = lookalike(host, &known_domains) {
            add(Danger, PhishingReason::LookalikeLink { domain: clean(host), imitates });
        }
        // https://bank.com@evil.example: what looks like the site is a username.
        let user = link.target.username().replace("%2E", ".").to_lowercase();
        if domains::looks_like_site(&user) && registrable(&user) != registrable(host) {
            add(
                Danger,
                PhishingReason::MisleadingLink { shown: clean(&user), actual: clean(host) },
            );
        }
        let Some(shown) = &link.shown else { continue };
        let site = registrable(shown);
        // A verified sender that shows its own site through a click tracker is fine.
        let own_site = headers.verdict == auth::Verdict::Pass && site == from_domain;
        if site.is_some() && site != registrable(host) && !own_site && !links::is_rewriter(host) {
            add(
                Caution,
                PhishingReason::MisleadingLink { shown: clean(shown), actual: clean(host) },
            );
        }
    }

    if found.is_empty() {
        return None;
    }
    // On its own a sender that cannot be verified, or an odd link, may be innocent; not together.
    let level = match found.iter().map(|(l, _)| *l).max() {
        Some(Caution) if not_verified && found.len() > 1 => Danger,
        Some(l) => l,
        None => return None,
    };
    // The most serious first.
    found.sort_by_key(|(l, _)| std::cmp::Reverse(*l));
    let mut reasons: Vec<_> = found.into_iter().map(|(_, r)| r).take(MAX_REASONS).collect();
    if let Some(reply) = headers.reply_to
        && domain_of(&reply).and_then(registrable) != from_domain
    {
        reasons.push(PhishingReason::ReplyElsewhere { address: clean(&reply) });
    }
    Some(PhishingReport { level, reasons })
}

fn domain_of(email: &str) -> Option<&str> {
    email.trim().rsplit_once('@').map(|(_, d)| d).filter(|d| !d.is_empty())
}

/// First email address written inside a text.
fn address_in(text: &str) -> Option<String> {
    text.split(|c: char| {
        !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | '@' | '%'))
    })
    .map(|w| w.trim_matches('.').to_lowercase())
    .find(|w| w.matches('@').count() == 1 && domain_of(w).is_some_and(domains::looks_like_site))
}

fn normal_name(name: &str) -> String {
    let name = name.replace(['"', '\'', ','], " ").to_lowercase();
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Contact with this name, if none of the contacts called that has the address. Single-word
/// names ("Ana") are too common to say anything.
fn impersonated(name: &str, email: &str, contacts: &[(String, Vec<String>)]) -> Option<String> {
    let name = normal_name(name);
    if !name.contains(' ') || has_address(contacts, email) {
        return None;
    }
    contacts
        .iter()
        .find(|(n, emails)| !emails.is_empty() && normal_name(n) == name)
        .map(|(n, _)| n.clone())
}

fn has_address(contacts: &[(String, Vec<String>)], email: &str) -> bool {
    contacts.iter().flat_map(|(_, e)| e).any(|e| e.trim().eq_ignore_ascii_case(email))
}

/// Text from the message fit to be shown inside a warning: without control or direction
/// characters, and short.
fn clean(s: &str) -> String {
    let mut out: String =
        s.chars().filter(|c| !c.is_control() && !links::is_invisible(*c)).take(81).collect();
    if out.chars().count() > 80 {
        out.pop();
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests;
