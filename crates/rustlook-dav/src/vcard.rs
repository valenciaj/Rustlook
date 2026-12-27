// SPDX-License-Identifier: GPL-3.0-or-later
//! vCard contacts (RFC 6350 and 2426): what Rustlook stores of a card.

use crate::text::{Property, decode, escape, fold, parse_line, split_escaped, unescape, unfold};
use base64::Engine as _;
use chrono::{DateTime, NaiveDateTime, Utc};
use rustlook_core::{CustomField, NewContact, photo};
use std::borrow::Cow;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Card {
    pub uid: String,
    pub full_name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    pub organization: String,
    pub notes: String,
    /// `None`: the card says nothing about them, and not every server keeps them.
    pub categories: Option<Vec<String>>,
    pub custom: Option<Vec<CustomField>>,
    pub photo: Option<Photo>,
}

/// Picture of the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Photo {
    /// Image file of a kind that can be shown.
    Data(Vec<u8>),
    /// The card only says where it is. Anyone can write that address in a card: see
    /// [`crate::Client::photo`] before asking for it.
    Link(String),
}

/// Custom fields: a text with the label in its first line and then the value. It is a single text
/// because servers read and write back unknown properties as such. Empty: there are none.
const CUSTOM: &str = "X-RUSTLOOK-FIELD";

impl From<NewContact> for Card {
    fn from(c: NewContact) -> Self {
        Self {
            uid: c.uid,
            full_name: c.full_name,
            emails: c.emails,
            phones: c.phones,
            organization: c.organization,
            notes: c.notes,
            categories: Some(c.categories),
            custom: Some(c.custom),
            photo: None,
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
            "PHOTO" if card.photo.is_none() => card.photo = parse_photo(&p.value),
            "CATEGORIES" => card.categories.get_or_insert_default().extend(
                split_escaped(&p.value, ',')
                    .iter()
                    .map(|c| unescape(c).trim().to_string())
                    .filter(|c| !c.is_empty()),
            ),
            CUSTOM => {
                let list = card.custom.get_or_insert_default();
                if let Some((label, value)) = unescape(&p.value).split_once('\n') {
                    list.push(CustomField { label: label.into(), value: value.into() });
                }
            }
            _ => {}
        }
    }
    if card.full_name.is_empty() {
        card.full_name = name_parts.unwrap_or_default();
    }
    card
}

/// The value may be base64 (vCard 2.1 and 3.0), a `data:` URI (4.0) or the address of the image.
fn parse_photo(value: &str) -> Option<Photo> {
    let value = unescape(value.trim());
    let lower = value.get(..8).unwrap_or_default().to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Some(Photo::Link(value));
    }
    let text = match lower.starts_with("data:") {
        true => value.split_once(";base64,")?.1,
        false => value.as_str(),
    };
    if text.len() / 4 * 3 > photo::MAX_BYTES {
        return None;
    }
    let text: String = text.chars().filter(|c| !c.is_whitespace() && *c != '=').collect();
    let data = base64::engine::general_purpose::STANDARD_NO_PAD.decode(text).ok()?;
    photo::media_type(&data).map(|_| Photo::Data(data))
}

/// `v4`: as vCard 4.0 writes it.
fn photo_line(p: &Photo, v4: bool) -> Option<String> {
    Some(match p {
        Photo::Data(data) => {
            let kind = photo::media_type(data)?;
            let text = base64::engine::general_purpose::STANDARD.encode(data);
            if v4 {
                format!("PHOTO:data:{kind};base64,{text}")
            } else {
                let kind = kind.trim_start_matches("image/").to_uppercase();
                format!("PHOTO;ENCODING=b;TYPE={kind}:{text}")
            }
        }
        Photo::Link(url) if v4 => format!("PHOTO:{url}"),
        Photo::Link(url) => format!("PHOTO;VALUE=uri:{url}"),
    })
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
    if let Some(l) = c.categories.as_deref().filter(|l| !l.is_empty()) {
        put(categories_line(l));
    }
    for f in c.custom.iter().flatten() {
        put(custom_line(f));
    }
    if let Some(l) = c.photo.as_ref().and_then(|p| photo_line(p, false)) {
        put(l);
    }
    put("END:VCARD".into());
    out
}

fn categories_line(l: &[String]) -> String {
    format!("CATEGORIES:{}", l.iter().map(|c| escape(c)).collect::<Vec<_>>().join(","))
}

fn custom_line(f: &CustomField) -> String {
    format!("{CUSTOM}:{}", escape(&format!("{}\n{}", f.label, f.value)))
}

/// Puts the data of `c` in the card that the server has, and leaves everything else as it was:
/// photo, postal addresses, birthday, kind of phone... `None` if `vcf` is not a card.
pub fn update_vcf(vcf: &str, c: &Card) -> Option<String> {
    let old = parse_card(vcf)?;
    let all = unfold(vcf);
    let begin = all.iter().position(|l| l.trim().eq_ignore_ascii_case("BEGIN:VCARD"))?;
    let len = all[begin..].iter().position(|l| l.trim().eq_ignore_ascii_case("END:VCARD"))?;
    let body = &all[begin + 1..begin + len];

    // What changes: which properties go away and what goes in their place.
    let mut replaced: Vec<&str> = Vec::new();
    let mut new: Vec<String> = Vec::new();
    if c.full_name != old.full_name {
        replaced.extend(["FN", "N"]);
        new.push(format!("FN:{}", escape(&c.full_name)));
        new.push(format!("N:;{};;;", escape(&c.full_name)));
    }
    let lists = [
        ("EMAIL", &old.emails, &c.emails, "EMAIL;TYPE=INTERNET"),
        ("TEL", &old.phones, &c.phones, "TEL"),
    ];
    for (name, before, after, start) in lists {
        if before == after {
            continue;
        }
        replaced.push(name);
        // The ones that stay keep their line, with its type and label.
        let mut lines: Vec<(&String, &String)> =
            before.iter().zip(body.iter().filter(|l| is(l, name))).collect();
        for v in after {
            match lines.iter().position(|(b, _)| *b == v) {
                Some(i) => new.push(lines.remove(i).1.clone()),
                None => new.push(format!("{start}:{}", escape(v))),
            }
        }
    }
    for (name, before, after) in
        [("ORG", &old.organization, &c.organization), ("NOTE", &old.notes, &c.notes)]
    {
        if before != after {
            replaced.push(name);
            new.extend((!after.is_empty()).then(|| format!("{name}:{}", escape(after))));
        }
    }
    if let Some(l) =
        c.categories.as_ref().filter(|l| **l != old.categories.clone().unwrap_or_default())
    {
        replaced.push("CATEGORIES");
        new.extend((!l.is_empty()).then(|| categories_line(l)));
    }
    if let Some(l) = c.custom.as_ref().filter(|l| **l != old.custom.clone().unwrap_or_default()) {
        replaced.push(CUSTOM);
        new.extend(l.iter().map(custom_line));
        // Says that there are none, and not that the server does not keep them.
        new.extend(l.is_empty().then(|| format!("{CUSTOM}:")));
    }

    // The one on the server, even if it is of an unknown kind, is never replaced.
    if let Some(p) = c.photo.as_ref().filter(|_| !body.iter().any(|l| is(l, "PHOTO"))) {
        let v4 = body.iter().any(|l| is(l, "VERSION") && l.trim_end().ends_with(":4.0"));
        new.extend(photo_line(p, v4));
    }

    let mut lines: Vec<&String> =
        body.iter().filter(|l| !replaced.iter().any(|n| is(l, n))).collect();
    lines.extend(&new);
    // "item1.X-ABLabel" only makes sense next to its "item1.EMAIL".
    let removed: Vec<&str> =
        body.iter().filter(|l| !lines.contains(l)).filter_map(|l| group(l)).collect();
    let mut out = String::new();
    fold("BEGIN:VCARD", &mut out);
    for l in lines
        .iter()
        .filter(|l| !(is(l, "X-ABLABEL") && group(l).is_some_and(|g| removed.contains(&g))))
    {
        fold(l, &mut out);
    }
    fold("END:VCARD", &mut out);
    Some(out)
}

/// Is this line the property `name`, whatever its group?
fn is(line: &str, name: &str) -> bool {
    let head = line.split([':', ';']).next().unwrap_or_default();
    head.rsplit('.').next().unwrap_or(head).trim().eq_ignore_ascii_case(name)
}

fn group(line: &str) -> Option<&str> {
    line.split([':', ';']).next()?.rsplit_once('.').map(|(g, _)| g)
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

    const GIF: &[u8] = b"GIF89a\x01\0\x01\0\0\0\0;";

    #[test]
    fn photos() {
        let photo = |line: &str| {
            parse_card(&format!("BEGIN:VCARD\nFN:A\n{line}\nEND:VCARD\n")).unwrap().photo
        };
        let gif = Some(Photo::Data(GIF.to_vec()));
        assert_eq!(photo("PHOTO;ENCODING=b;TYPE=GIF:R0lGODlhAQABAA\n AAADs="), gif);
        assert_eq!(photo("PHOTO;GIF;ENCODING=BASE64:R0lGODlhAQABAAAAADs="), gif);
        assert_eq!(photo("PHOTO:data:image/gif;base64,R0lGODlhAQABAAAAADs="), gif);
        // Some servers escape it as if it were text.
        assert_eq!(photo("item1.PHOTO:data:image/gif\\;base64\\,R0lGODlhAQABAAAAADs"), gif);
        let link = Some(Photo::Link("https://example.org/a;b.jpg".into()));
        assert_eq!(photo("PHOTO;VALUE=uri:https://example.org/a;b.jpg"), link);
        assert_eq!(photo("PHOTO;ENCODING=b:aG9sYQ=="), None, "not an image");
        assert_eq!(photo("PHOTO:"), None);
        assert_eq!(photo("PHOTO:ñandúñandú"), None);

        // Only added where there is none.
        let card = |version: &str, rest: &str| {
            format!("BEGIN:VCARD\r\nVERSION:{version}\r\nFN:A\r\n{rest}END:VCARD\r\n")
        };
        let c = Card { photo: gif, ..parse_card(&card("4.0", "")).unwrap() };
        let v4 = update_vcf(&card("4.0", ""), &c).unwrap();
        assert!(v4.contains("PHOTO:data:image/gif;base64,R0lGOD"), "{v4}");
        let v3 = update_vcf(&card("3.0", ""), &c).unwrap();
        assert!(v3.contains("PHOTO;ENCODING=b;TYPE=GIF:R0lGOD"), "{v3}");
        for v in [v3, v4] {
            assert_eq!(parse_card(&v).unwrap(), c);
        }
        let unknown = card("4.0", "PHOTO:data:image/heic;base64,AAAA\r\n");
        assert_eq!(update_vcf(&unknown, &c).unwrap(), unknown);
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
            categories: Some(vec!["Amigos, y familia".into(), "Trabajo".into()]),
            custom: Some(vec![CustomField { label: "A;b".into(), value: "x: y;\nz".into() }]),
            photo: Some(Photo::Data(GIF.to_vec())),
        };
        assert_eq!(parse_card(&to_vcf(&c)).unwrap(), c);
    }

    const FULL: &str = "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:u1\r\nFN:Ana Ruiz\r\nN:Ruiz;Ana;;;\r\n\
        item1.EMAIL;TYPE=work:ana@work.es\r\nitem1.X-ABLabel:Oficina\r\n\
        EMAIL;TYPE=home:ana@x.es\r\nTEL;VALUE=uri;TYPE=cell:tel:+34600\r\nORG:ACME;Ventas\r\n\
        BDAY:19800503\r\nADR;TYPE=home:;;Calle 1;León;;24001;ES\r\nPHOTO:data:image/png;base64,AAAA\r\n\
        CATEGORIES:Amigos\r\nEND:VCARD\r\n";

    #[test]
    fn updating_keeps_what_is_not_understood() {
        let mut c = parse_card(FULL).unwrap();
        assert_eq!(update_vcf(FULL, &c).unwrap(), FULL, "nothing changes");

        c.emails = vec!["ana@x.es".into(), "ana@new.es".into()];
        c.phones.push("911 000 000".into());
        c.categories = Some(vec!["Trabajo".into()]);
        c.custom = Some(vec![CustomField { label: "Talla".into(), value: "M".into() }]);
        let v = update_vcf(FULL, &c).unwrap();
        assert_eq!(parse_card(&v).unwrap(), c);
        for kept in [
            "BDAY:19800503",
            "ADR;TYPE=home:",
            "PHOTO:data",
            "N:Ruiz;Ana",
            "ORG:ACME;Ventas",
            "EMAIL;TYPE=home:ana@x.es",
            "TEL;VALUE=uri;TYPE=cell:tel:+34600",
            "VERSION:4.0",
        ] {
            assert!(v.contains(kept), "{kept}\n{v}");
        }
        assert!(
            !v.contains("Oficina") && !v.contains("ana@work.es") && !v.contains("Amigos"),
            "{v}"
        );

        // Unknown categories are left alone; no custom fields is not the same as saying nothing.
        c.categories = None;
        c.custom = Some(vec![]);
        let v = parse_card(&update_vcf(&v, &c).unwrap()).unwrap();
        assert_eq!((v.categories, v.custom), (Some(vec!["Trabajo".into()]), Some(vec![])));
        assert_eq!(update_vcf("nada", &c), None);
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
