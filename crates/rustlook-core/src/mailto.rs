// SPDX-License-Identifier: GPL-3.0-or-later
//! `mailto:` links (RFC 6068).

use crate::{Address, OutgoingMessage, parse_address_list};
use percent_encoding::percent_decode_str;

const SCHEME: &str = "mailto:";

/// Whether `s` is a `mailto:` link.
pub fn is_mailto(s: &str) -> bool {
    s.get(..SCHEME.len()).is_some_and(|p| p.eq_ignore_ascii_case(SCHEME))
}

/// The message a `mailto:` link asks to write, or `None` if it is not one.
///
/// Links come from any web page: only recipients, subject, text and the message being replied to
/// are read. Anything else is ignored, above all the non-standard `attach`, which would let a
/// page add files from the computer.
pub fn parse_mailto(link: &str) -> Option<OutgoingMessage> {
    if !is_mailto(link) {
        return None;
    }
    // Without the fragment: a literal '#' has to be encoded.
    let rest = link[SCHEME.len()..].split('#').next().unwrap_or_default();
    let (to, fields) = rest.split_once('?').unwrap_or((rest, ""));
    // "mailto://ana@example.com" is wrong but it is seen.
    let mut m = OutgoingMessage { to: addresses(to.trim_start_matches('/')), ..Default::default() };
    for field in fields.split('&') {
        let (name, value) = field.split_once('=').unwrap_or((field, ""));
        match decode(name).to_ascii_lowercase().as_str() {
            "to" => m.to.extend(addresses(value)),
            "cc" => m.cc.extend(addresses(value)),
            "bcc" => m.bcc.extend(addresses(value)),
            "subject" => m.subject = header(value),
            "body" => {
                if !m.body_text.is_empty() {
                    m.body_text.push('\n');
                }
                m.body_text.push_str(&text(value));
            }
            "in-reply-to" => {
                let id = header(value);
                if id.starts_with('<') && id.ends_with('>') && !id.contains(char::is_whitespace) {
                    m.references = vec![id.clone()];
                    m.in_reply_to = Some(id);
                }
            }
            _ => {}
        }
    }
    Some(m)
}

/// '+' is not a space here, unlike in web forms.
fn decode(s: &str) -> String {
    percent_decode_str(s).decode_utf8_lossy().into_owned()
}

/// Value of a header: a single line.
fn header(s: &str) -> String {
    let line: String = decode(s).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    line.trim().to_string()
}

fn text(s: &str) -> String {
    let lines = decode(s).replace("\r\n", "\n").replace('\r', "\n");
    lines.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
}

/// An address that is not valid is kept as it is, so that the composer shows it.
fn addresses(s: &str) -> Vec<Address> {
    s.split(',')
        .map(header)
        .filter(|a| !a.is_empty())
        .flat_map(|a| {
            parse_address_list(&a).unwrap_or_else(|_| vec![Address { name: None, email: a }])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emails(list: &[Address]) -> Vec<&str> {
        list.iter().map(|a| a.email.as_str()).collect()
    }

    #[test]
    fn reads_recipients_subject_and_body() {
        let m = parse_mailto(
            "mailto:ana@example.com,luis@example.com?cc=eva@example.com&BCC=jon@example.com\
             &to=mar@example.com&subject=Reuni%C3%B3n%20a+b&body=Hola%0D%0A%0D%0Aadi%C3%B3s",
        )
        .unwrap();
        assert_eq!(emails(&m.to), ["ana@example.com", "luis@example.com", "mar@example.com"]);
        assert_eq!(emails(&m.cc), ["eva@example.com"]);
        assert_eq!(emails(&m.bcc), ["jon@example.com"]);
        assert_eq!(m.subject, "Reunión a+b");
        assert_eq!(m.body_text, "Hola\n\nadiós");
    }

    #[test]
    fn accepts_the_forms_seen_in_the_wild() {
        assert_eq!(parse_mailto("mailto:").unwrap().to, []);
        assert_eq!(
            emails(&parse_mailto("MAILTO://a@example.com#x").unwrap().to),
            ["a@example.com"]
        );
        let m = parse_mailto("mailto:Ana%20P%20%3Ca%40example.com%3E").unwrap();
        assert_eq!(m.to[0].name.as_deref(), Some("Ana P"));
        assert_eq!(emails(&m.to), ["a@example.com"]);
        // Shown so that it can be corrected.
        assert_eq!(emails(&parse_mailto("mailto:ana").unwrap().to), ["ana"]);
        // Not UTF-8, cut short or not an escape.
        assert_eq!(parse_mailto("mailto:?subject=%FF%4&x").unwrap().subject, "\u{fffd}%4");
        for other in ["https://example.com", "mail", "", "ñañaña:"] {
            assert!(parse_mailto(other).is_none(), "{other}");
        }
    }

    #[test]
    fn a_page_cannot_add_files_or_headers() {
        let m = parse_mailto(
            "mailto:a@example.com?attach=/etc/passwd&attachment=/etc/passwd&from=b@example.com\
             &subject=x%0D%0ABcc:%20c@example.com&body=%00%1B[1m",
        )
        .unwrap();
        assert!(m.attachments.is_empty() && m.bcc.is_empty());
        assert_eq!(m.subject, "x  Bcc: c@example.com");
        assert_eq!(m.body_text, "[1m");
    }

    #[test]
    fn keeps_the_conversation() {
        let m = parse_mailto("mailto:l@example.com?In-Reply-To=%3C1@example.com%3E").unwrap();
        assert_eq!(m.in_reply_to.as_deref(), Some("<1@example.com>"));
        assert_eq!(m.references, ["<1@example.com>"]);
        assert!(parse_mailto("mailto:?in-reply-to=1").unwrap().in_reply_to.is_none());
    }
}
