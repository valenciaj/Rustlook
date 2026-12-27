// SPDX-License-Identifier: GPL-3.0-or-later
//! Content lines common to iCalendar (RFC 5545) and vCard (RFC 6350): folding, parameters and
//! escapes.

/// A property: `NAME;PARAM=value:VALUE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub value: String,
}

impl Property {
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Text of a file. Old programs do not write UTF-8.
pub fn decode(bytes: &[u8]) -> String {
    if let Some((encoding, bom)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding.decode_without_bom_handling(&bytes[bom..]).0.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned(),
    }
}

/// Unfolds the lines (those starting with a space or tab continue the previous one).
pub fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix([' ', '\t'])
            && let Some(last) = out.last_mut()
        {
            last.push_str(rest);
            continue;
        }
        if !line.is_empty() {
            out.push(line.to_string());
        }
    }
    out
}

/// Splits name, parameters and value, honouring quotes in the parameters.
pub fn parse_line(line: &str) -> Option<Property> {
    let mut in_quotes = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = split_unquoted(head, ';').into_iter();
    let name = parts.next()?.trim();
    // Removes the vCard group ("item1.EMAIL").
    let name = name.rsplit('.').next().unwrap_or(name).to_ascii_uppercase();
    let params = parts
        .map(|p| {
            // vCard 2.1 leaves out the name ("TEL;WORK").
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (k.trim().to_ascii_uppercase(), v.trim().trim_matches('"').to_string())
        })
        .collect();
    Some(Property { name, params, value: value.to_string() })
}

fn split_unquoted(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c == sep && !quoted {
            out.push(&s[start..i]);
            start = i + c.len_utf8();
        }
    }
    out.push(&s[start..]);
    out
}

/// Removes the escapes of a text value (`\n`, `\,`, `\;`, `\\`).
pub fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Splits a compound value (`N`, `ORG`) at unescaped `sep`.
pub fn split_escaped(v: &str, sep: char) -> Vec<String> {
    let (mut out, mut cur, mut esc) = (Vec::new(), String::new(), false);
    for c in v.chars() {
        if esc {
            cur.push('\\');
            cur.push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == sep {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

pub fn escape(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
}

/// Folds a line at 75 octets without splitting UTF-8 characters, with CRLF.
pub fn fold(line: &str, out: &mut String) {
    let mut len = 0;
    for c in line.chars() {
        let n = c.len_utf8();
        if len + n > 75 {
            out.push_str("\r\n ");
            len = 1;
        }
        out.push(c);
        len += n;
    }
    out.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfold_and_parse() {
        let lines =
            unfold("SUMMARY:Hola\r\n  mundo\r\nDTSTART;TZID=\"Europe/Madrid\":20261218T090000\r\n");
        assert_eq!(
            lines,
            vec!["SUMMARY:Hola mundo", "DTSTART;TZID=\"Europe/Madrid\":20261218T090000"]
        );
        let p = parse_line(&lines[1]).unwrap();
        assert_eq!(
            (p.name.as_str(), p.param("tzid"), p.value.as_str()),
            ("DTSTART", Some("Europe/Madrid"), "20261218T090000")
        );
        let g = parse_line("item1.EMAIL;TYPE=\"a:b\":x@y.es").unwrap();
        assert_eq!(
            (g.name.as_str(), g.param("TYPE"), g.value.as_str()),
            ("EMAIL", Some("a:b"), "x@y.es")
        );
    }

    #[test]
    fn escapes_roundtrip() {
        let s = "a, b; c\\d\nsegunda";
        assert_eq!(unescape(&escape(s)), s);
    }

    #[test]
    fn folding_keeps_utf8() {
        let mut out = String::new();
        fold(&format!("DESCRIPTION:{}", "ñ".repeat(60)), &mut out);
        for l in out.split("\r\n").filter(|l| !l.is_empty()) {
            assert!(l.len() <= 75, "{}", l.len());
        }
        assert_eq!(unfold(&out)[0], format!("DESCRIPTION:{}", "ñ".repeat(60)));
    }
}
