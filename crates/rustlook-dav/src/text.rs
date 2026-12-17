// SPDX-License-Identifier: GPL-3.0-or-later
//! Líneas de contenido comunes a iCalendar (RFC 5545) y vCard (RFC 6350):
//! plegado, parámetros y escapes.

/// Una propiedad: `NOMBRE;PARAM=valor:VALOR`.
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

/// Despliega las líneas (las que empiezan por espacio o tabulador siguen a la anterior).
pub fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix([' ', '\t']) {
            if let Some(last) = out.last_mut() {
                last.push_str(rest);
                continue;
            }
        }
        if !line.is_empty() {
            out.push(line.to_string());
        }
    }
    out
}

/// Separa nombre, parámetros y valor, respetando comillas en los parámetros.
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
    // Quita el grupo de vCard («item1.EMAIL»).
    let name = name.rsplit('.').next().unwrap_or(name).to_ascii_uppercase();
    let params = parts
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((k.trim().to_ascii_uppercase(), v.trim().trim_matches('"').to_string()))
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

/// Quita los escapes de un valor de texto (`\n`, `\,`, `\;`, `\\`).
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

/// Separa un valor compuesto (`N`, `ORG`) por `sep` sin escapar.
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

/// Pliega una línea a 75 octetos sin partir caracteres UTF-8, con CRLF.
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
