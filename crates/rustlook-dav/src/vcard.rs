// SPDX-License-Identifier: GPL-3.0-or-later
//! vCard contacts (RFC 6350 and 2426): what Rustlook stores of a card.

use rustlook_core::CustomField;

use crate::text::{escape, fold, parse_line, split_escaped, unescape, unfold};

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
}

/// Custom fields: a text with the label in its first line and then the value. It is a single text
/// because servers read and write back unknown properties as such. Empty: there are none.
const CUSTOM: &str = "X-RUSTLOOK-FIELD";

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
    None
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
    if let Some(l) = c.categories.as_deref().filter(|l| !l.is_empty()) {
        put(categories_line(l));
    }
    for f in c.custom.iter().flatten() {
        put(custom_line(f));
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
}
