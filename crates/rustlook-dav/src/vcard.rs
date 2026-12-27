// SPDX-License-Identifier: GPL-3.0-or-later
//! vCard contacts (RFC 6350 and 2426): what Rustlook stores of a card.

use crate::text::{escape, fold, parse_line, split_escaped, unescape, unfold};
use chrono::{DateTime, NaiveDateTime, Utc};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Card {
    pub uid: String,
    pub full_name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    pub organization: String,
    pub notes: String,
}

/// Reads the first card.
pub fn parse_card(vcf: &str) -> Option<Card> {
    let mut card = Card::default();
    let (mut inside, mut name_parts) = (false, None::<String>);
    for line in unfold(vcf) {
        let Some(p) = parse_line(&line) else { continue };
        match p.name.as_str() {
            "BEGIN" if p.value.eq_ignore_ascii_case("VCARD") => inside = true,
            "END" if inside && p.value.eq_ignore_ascii_case("VCARD") => {
                if card.full_name.is_empty() {
                    card.full_name = name_parts.unwrap_or_default();
                }
                return Some(card);
            }
            _ if !inside => {}
            "UID" => card.uid = p.value.trim().to_string(),
            "FN" => card.full_name = unescape(p.value.trim()),
            // N: surname;name;... → "name surname" if FN is missing.
            "N" => {
                let f: Vec<String> =
                    split_escaped(&p.value, ';').iter().map(|s| unescape(s)).collect();
                let name = [f.get(1), f.first()]
                    .into_iter()
                    .flatten()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                name_parts = Some(name);
            }
            "EMAIL" => card.emails.push(unescape(p.value.trim())),
            "TEL" => card.phones.push(unescape(p.value.trim().trim_start_matches("tel:"))),
            "ORG" => {
                let first = split_escaped(&p.value, ';').into_iter().next().unwrap_or_default();
                card.organization = unescape(first.trim());
            }
            "NOTE" => card.notes = unescape(&p.value),
            _ => {}
        }
    }
    None
}

/// When the card was last changed. REV can be `20261201T100000Z` or `2026-12-01T10:00:00Z`.
pub fn modified(vcf: &str) -> Option<DateTime<Utc>> {
    let rev = unfold(vcf).iter().filter_map(|l| parse_line(l)).find(|p| p.name == "REV")?;
    let v = rev.value.trim();
    DateTime::parse_from_rfc3339(v)
        .map(|t| t.to_utc())
        .or_else(|_| NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%SZ").map(|t| t.and_utc()))
        .ok()
}

/// vCard 3.0 card (the one almost every server and phone understands).
pub fn to_vcf(c: &Card) -> String {
    let mut out = String::new();
    let mut put = |l: String| fold(&l, &mut out);
    put("BEGIN:VCARD".into());
    put("VERSION:3.0".into());
    put("PRODID:-//Rustlook//Rustlook//EN".into());
    put(format!("UID:{}", c.uid));
    put(format!("REV:{}", Utc::now().format("%Y%m%dT%H%M%SZ")));
    put(format!("FN:{}", escape(&c.full_name)));
    // N is mandatory in 3.0: the whole name as the given name.
    put(format!("N:;{};;;", escape(&c.full_name)));
    for e in &c.emails {
        put(format!("EMAIL;TYPE=INTERNET:{}", escape(e)));
    }
    for t in &c.phones {
        put(format!("TEL:{}", escape(t)));
    }
    if !c.organization.is_empty() {
        put(format!("ORG:{}", escape(&c.organization)));
    }
    if !c.notes.is_empty() {
        put(format!("NOTE:{}", escape(&c.notes)));
    }
    put("END:VCARD".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v4_and_v3() {
        let v4 = "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:urn:uuid:1\r\nN:Pérez;Pepe;;;\r\n\
            item1.EMAIL;TYPE=work:pepe@x.es\r\nEMAIL:p2@x.es\r\nTEL;VALUE=uri:tel:+34600\r\n\
            ORG:ACME\\, S.A.;Ventas\r\nNOTE:Hola\\nadiós\r\nEND:VCARD\r\n";
        let c = parse_card(v4).unwrap();
        assert_eq!(c.full_name, "Pepe Pérez");
        assert_eq!(c.emails, ["pepe@x.es", "p2@x.es"]);
        assert_eq!(c.phones, ["+34600"]);
        assert_eq!(c.organization, "ACME, S.A.");
        assert_eq!(c.notes, "Hola\nadiós");
    }

    #[test]
    fn last_change() {
        let at = |rev: &str| modified(&format!("BEGIN:VCARD\r\n{rev}\r\nEND:VCARD\r\n"));
        let t = "2026-12-01T10:00:00Z".parse().ok();
        assert_eq!(at("REV:20261201T100000Z"), t);
        assert_eq!(at("REV:2026-12-01T10:00:00Z"), t);
        assert_eq!((at("REV:ayer"), at("NOTE:x")), (None, None));
    }

    #[test]
    fn roundtrip() {
        let c = Card {
            uid: "u@rustlook".into(),
            full_name: "Lucía Gómez".into(),
            emails: vec!["lucia@x.es".into(), "l@y.es".into()],
            phones: vec!["600 111 222".into()],
            organization: "Empresa; S.L.".into(),
            notes: "Nota\nlarga".into(),
        };
        assert_eq!(parse_card(&to_vcf(&c)).unwrap(), c);
    }
}
