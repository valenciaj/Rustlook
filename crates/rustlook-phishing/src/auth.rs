// SPDX-License-Identifier: GPL-3.0-or-later
//! What the receiving server found out about the sender (`Authentication-Results`, RFC 8601).

use crate::domains::registrable;
use mail_parser::MessageParser;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Verdict {
    /// The server says nothing, or nothing conclusive.
    #[default]
    Unknown,
    /// DMARC passes, and it is the user's own server that says so.
    Pass,
    Fail,
}

#[derive(Debug, Default)]
pub struct Headers {
    pub verdict: Verdict,
    /// It fails and the domain asks for such mail to be rejected or set aside.
    pub strict: bool,
    pub reply_to: Option<String>,
}

pub fn read(raw: &[u8], imap_host: &str) -> Headers {
    let Some(msg) = MessageParser::default().parse_headers(raw) else { return Headers::default() };
    let reply_to = msg
        .reply_to()
        .and_then(|a| a.first())
        .and_then(|a| a.address())
        .map(|a| a.trim().to_lowercase());
    // Each server adds its headers on top: the first one is from the last server, ours. Those
    // below may have been written by anyone, except those bearing the same name.
    let mut results: Vec<(String, String)> = Vec::new();
    for (name, value) in msg.headers_raw() {
        if !name.eq_ignore_ascii_case("Authentication-Results") {
            continue;
        }
        let value = value.to_ascii_lowercase();
        let (id, rest) = split_server(&value);
        if results.first().is_none_or(|(first, _)| *first == id) {
            results.push((id, rest));
        }
    }
    let Some((server, _)) = results.first() else {
        return Headers { reply_to, ..Default::default() };
    };
    let trusted = is_own_server(server, imap_host);
    let all = results.iter().map(|(_, r)| r.as_str()).collect::<Vec<_>>().join(";");
    let (dmarc, spf, dkim) =
        (results_of(&all, "dmarc"), results_of(&all, "spf"), { results_of(&all, "dkim") });
    let has = |r: &[String], v: &str| r.iter().any(|x| x == v);
    let list = msg.header_raw("List-Id").is_some();

    let verdict = if has(&dmarc, "pass") {
        if trusted { Verdict::Pass } else { Verdict::Unknown }
    } else if has(&results_of(&all, "arc"), "pass") {
        // Forwarded by someone who did check it.
        Verdict::Unknown
    } else if has(&dmarc, "fail") || (dmarc.is_empty() && has(&spf, "fail") && !has(&dkim, "pass"))
    {
        Verdict::Fail
    } else {
        Verdict::Unknown
    };
    let compact: String = all.chars().filter(|c| !c.is_whitespace()).collect();
    let rejects = ["p=reject", "p=quarantine", "action=oreject", "action=quarantine"];
    // Lists change the messages, which breaks the check without there being any deceit.
    let strict = verdict == Verdict::Fail && !list && rejects.iter().any(|p| compact.contains(p));
    Headers { verdict, strict, reply_to }
}

/// Separates the server's name from the results. Microsoft leaves the name out.
fn split_server(value: &str) -> (String, String) {
    let (first, rest) = value.split_once(';').unwrap_or((value, ""));
    if without_comments(first).contains('=') {
        return (String::new(), value.to_string());
    }
    let id = without_comments(first).split_whitespace().next().unwrap_or_default().to_string();
    (id, rest.to_string())
}

/// Is that name the user's mail server? Any sender can write a header saying that everything is
/// fine, but the server removes those that bear its own name.
fn is_own_server(server: &str, imap_host: &str) -> bool {
    let site = registrable(server);
    let imap = registrable(imap_host);
    let imap = match imap.as_deref() {
        Some("gmail.com" | "googlemail.com") => Some("google.com".to_string()),
        _ => imap,
    };
    site.is_some() && site == imap
}

/// Results of a method: `dkim=pass (…) header.d=x; dkim=fail` gives `pass` and `fail`.
fn results_of(all: &str, method: &str) -> Vec<String> {
    without_comments(all)
        .split(';')
        .filter_map(|part| {
            let (name, rest) = part.trim().split_once('=')?;
            // The method may carry a version: `dkim/1`.
            let name = name.trim().split('/').next()?.trim();
            (name == method)
                .then(|| rest.trim().chars().take_while(|c| c.is_ascii_alphanumeric()).collect())
        })
        .collect()
}

fn without_comments(s: &str) -> String {
    let mut depth = 0usize;
    s.chars()
        .filter(|c| match c {
            '(' => {
                depth += 1;
                false
            }
            ')' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => depth == 0,
        })
        .collect()
}
