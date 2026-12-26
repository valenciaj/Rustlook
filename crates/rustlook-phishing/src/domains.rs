// SPDX-License-Identifier: GPL-3.0-or-later
//! Domains: who they belong to and which ones are written to look like others.

use url::{Host, Url};

/// Endings that are also file extensions: `notes.md` in a link is a file, not a site.
const FILE_ENDINGS: [&str; 7] = ["md", "zip", "rs", "sh", "py", "mov", "ps"];

/// The part of a domain that someone registers: `example.co.uk` for `mail.example.co.uk`.
/// `None` for IP addresses, names without a dot and unknown endings.
pub fn registrable(host: &str) -> Option<String> {
    let host = idna::domain_to_ascii(host.trim().trim_end_matches('.')).ok()?;
    let suffix = psl::suffix(host.as_bytes())?;
    if !suffix.is_known() {
        return None;
    }
    psl::domain_str(&host).map(str::to_string)
}

/// Is it the name of a site, such as `bank.com`? (Not `invoice.pdf`.)
pub fn looks_like_site(s: &str) -> bool {
    s.contains('.')
        && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-'))
        && registrable(s).is_some()
}

/// As `looks_like_site`, but also ruling out names that could well be files.
pub fn is_plain_site(s: &str) -> bool {
    looks_like_site(s) && !FILE_ENDINGS.contains(&s.rsplit('.').next().unwrap_or_default())
}

/// The IP address a link goes to, unless it is on the local network.
pub fn public_ip(u: &Url) -> Option<String> {
    match u.host()? {
        Host::Ipv4(ip) => {
            let local = ip.is_private() || ip.is_loopback() || ip.is_link_local();
            (!local).then(|| ip.to_string())
        }
        Host::Ipv6(ip) => {
            let local = ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local();
            (!local).then(|| ip.to_string())
        }
        Host::Domain(_) => None,
    }
}

/// If the domain imitates another one, which. Two cases: foreign letters identical to Latin
/// ones (`pаypal.com` with a Cyrillic а), and look-alike characters (`examp1e.com`), these only
/// against the domains the user knows.
pub fn lookalike(host: &str, known: &[String]) -> Option<String> {
    let domain = registrable(host)?;
    if known.contains(&domain) {
        return None;
    }
    let (unicode, _) = idna::domain_to_unicode(&domain);
    let latin: String = unicode.chars().map(to_latin).collect();
    if latin != unicode && latin.is_ascii() {
        return Some(latin);
    }
    let shape = skeleton(&latin);
    known.iter().find(|k| skeleton(k) == shape).cloned()
}

/// Reduces to one the characters that are confused at a glance.
fn skeleton(domain: &str) -> String {
    domain.replace("rn", "m").replace("vv", "w").replace('0', "o").replace('1', "l")
}

/// Latin letter that a Cyrillic or Greek one is drawn like. Accented letters stay as they are:
/// `españa.es` imitates nobody.
fn to_latin(c: char) -> char {
    match c {
        'а' | 'α' => 'a',
        'ь' => 'b',
        'с' | 'ϲ' => 'c',
        'ԁ' => 'd',
        'е' => 'e',
        'ɡ' => 'g',
        'һ' => 'h',
        'і' | 'ι' | 'ı' => 'i',
        'ј' | 'ϳ' => 'j',
        'к' | 'κ' => 'k',
        'ӏ' => 'l',
        'м' => 'm',
        'п' => 'n',
        'о' | 'ο' | 'օ' => 'o',
        'р' | 'ρ' => 'p',
        'ԛ' => 'q',
        'г' => 'r',
        'ѕ' => 's',
        'т' | 'τ' => 't',
        'υ' | 'ս' => 'u',
        'ν' | 'ѵ' => 'v',
        'ԝ' | 'ω' => 'w',
        'х' | 'χ' => 'x',
        'у' | 'γ' => 'y',
        c => c,
    }
}
