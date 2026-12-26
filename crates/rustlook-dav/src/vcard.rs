// SPDX-License-Identifier: GPL-3.0-or-later
//! vCard contacts (RFC 6350 and 2426): what Rustlook stores of a card.

use crate::text::{Property, decode, escape, fold, parse_line, split_escaped, unescape, unfold};
use rustlook_core::NewContact;
use std::borrow::Cow;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Card {
    pub uid: String,
    pub full_name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    pub organization: String,
    pub notes: String,
}

impl From<NewContact> for Card {
    fn from(c: NewContact) -> Self {
        Self {
            uid: c.uid,
            full_name: c.full_name,
            emails: c.emails,
            phones: c.phones,
            organization: c.organization,
            notes: c.notes,
        }
    }
}

/// Reads the first card.
pub fn parse_card(vcf: &str) -> Option<Card> {
    blocks(vcf).into_iter().next().map(|b| build(&b))
}

/// What a contacts file (`.vcf`) holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardFile {
    pub cards: Vec<Card>,
    /// Groups of contacts, which are written as one more card.
    pub groups: usize,
}

/// Reads all the cards of a file. `None` if there are none.
pub fn parse_file(vcf: &str) -> Option<CardFile> {
    let blocks = blocks(vcf);
    let (groups, people): (Vec<_>, Vec<_>) = blocks.iter().partition(|b| {
        b.iter().any(|p| {
            matches!(p.name.as_str(), "KIND" | "X-ADDRESSBOOKSERVER-KIND")
                && p.value.trim().eq_ignore_ascii_case("group")
        })
    });
    let cards = people.into_iter().map(|b| build(b)).collect();
    (!blocks.is_empty()).then_some(CardFile { cards, groups: groups.len() })
}

/// Contacts file with all the cards.
pub fn write_file(cards: &[Card]) -> String {
    cards.iter().map(to_vcf).collect()
}

/// Properties of each complete card.
fn blocks(vcf: &str) -> Vec<Vec<Property>> {
    let mut out = Vec::new();
    let mut current: Option<Vec<Property>> = None;
    for line in unfold(&join_soft_breaks(vcf)) {
        let Some(mut p) = parse_line(&line) else { continue };
        let is_card = p.value.trim().eq_ignore_ascii_case("VCARD");
        match p.name.as_str() {
            "BEGIN" if is_card => current = Some(Vec::new()),
            "END" if is_card => out.extend(current.take()),
            _ => {
                if let Some(card) = &mut current {
                    if is_quoted_printable(&p) {
                        p.value = decode_quoted_printable(&p.value, p.param("CHARSET"));
                    }
                    card.push(p);
                }
            }
        }
    }
    out
}

fn is_quoted_printable(p: &Property) -> bool {
    p.param("QUOTED-PRINTABLE").is_some()
        || p.param("ENCODING").is_some_and(|e| e.eq_ignore_ascii_case("QUOTED-PRINTABLE"))
}

/// vCard 2.1 breaks the long lines in quoted-printable with a final `=`, not with a space.
fn join_soft_breaks(vcf: &str) -> Cow<'_, str> {
    let quoted = |l: &str| {
        l.split_once(':').is_some_and(|(h, _)| h.to_ascii_uppercase().contains("QUOTED-PRINTABLE"))
    };
    if !vcf.lines().any(quoted) {
        return Cow::Borrowed(vcf);
    }
    let mut out = String::with_capacity(vcf.len());
    let mut open = false;
    for line in vcf.lines() {
        let soft = (open || quoted(line)).then(|| line.strip_suffix('=')).flatten();
        out.push_str(soft.unwrap_or(line));
        open = soft.is_some();
        if !open {
            out.push('\n');
        }
    }
    Cow::Owned(out)
}

fn decode_quoted_printable(v: &str, charset: Option<&str>) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
    let mut i = 0;
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'=', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    let text = match charset.and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes())) {
        Some(e) => e.decode_without_bom_handling(&out).0.into_owned(),
        None => decode(&out),
    };
    text.replace("\r\n", "\n")
}

fn build(props: &[Property]) -> Card {
    let mut card = Card::default();
    let mut name_parts = None::<String>;
    for p in props {
        match p.name.as_str() {
            "UID" => card.uid = p.value.trim().chars().filter(|c| !c.is_control()).collect(),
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
    if card.full_name.is_empty() {
        card.full_name = name_parts.unwrap_or_default();
    }
    card
}

/// vCard 3.0 card (the one almost every server and phone understands).
pub fn to_vcf(c: &Card) -> String {
    let mut out = String::new();
    let mut put = |l: String| fold(&l, &mut out);
    put("BEGIN:VCARD".into());
    put("VERSION:3.0".into());
    put("PRODID:-//Rustlook//Rustlook//EN".into());
    put(format!("UID:{}", c.uid));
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

    #[test]
    fn file_with_old_cards_and_groups() {
        let vcf = "BEGIN:VCARD\r\nVERSION:2.1\r\n\
            N;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:P=C3=A9rez;Jos=C3=A9;;;\r\n\
            TEL;CELL;PREF:600111222\r\nNOTE;ISO;CHARSET=ISO-8859-1;QUOTED-PRINTABLE:A=F1o=0D=0A=\r\n\
            nuevo=3D\r\nEND:VCARD\r\n\
            BEGIN:VCARD\r\nVERSION:3.0\r\nN:Amigos;;;;\r\nFN:Amigos\r\n\
            X-ADDRESSBOOKSERVER-KIND:group\r\nEND:VCARD\r\n\
            BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana\r\nPHOTO;ENCODING=b:AAAA\r\n BBBB=\r\n\
            EMAIL:ana@x.es\r\nEND:VCARD\r\nBEGIN:VCARD\r\nFN:Cortada";
        let f = parse_file(vcf).unwrap();
        assert_eq!((f.cards.len(), f.groups), (2, 1));
        assert_eq!(f.cards[0].full_name, "José Pérez");
        assert_eq!(f.cards[0].phones, ["600111222"]);
        assert_eq!(f.cards[0].notes, "Año\nnuevo=");
        assert_eq!((f.cards[1].full_name.as_str(), f.cards[1].emails.len()), ("Ana", 1));
        assert!(parse_file("BEGIN:VCALENDAR\nEND:VCALENDAR").is_none());

        let cards: Vec<Card> = f
            .cards
            .into_iter()
            .enumerate()
            .map(|(i, c)| Card { uid: format!("{i}"), ..c })
            .collect();
        assert_eq!(parse_file(&write_file(&cards)).unwrap().cards, cards);
    }

    #[test]
    fn encodings_of_the_file() {
        assert_eq!(decode("ñ".as_bytes()), "ñ");
        assert_eq!(decode(b"\xEF\xBB\xBFBEGIN"), "BEGIN");
        assert_eq!(decode(b"Mu\xF1oz"), "Muñoz");
        assert_eq!(decode(b"\xFF\xFEB\0"), "B");
    }
}
