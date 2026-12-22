// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks that every translatable text in the source code is in each catalogue, with the
//! same placeholders, and that the catalogues have no leftovers.

use std::collections::BTreeSet;
use std::path::Path;

type Key = (String, String);

/// Reads the string literal at the start of `code`. Returns it and what follows.
fn literal(code: &str) -> Option<(String, &str)> {
    let code = code.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = code.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &code[i + 1..])),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                // A backslash at the end of a line skips the following whitespace.
                '\n' => while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {},
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

fn collect(dir: &Path, found: &mut BTreeSet<Key>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let code = std::fs::read_to_string(&path).unwrap();
            for call in ["tr(", "trf!(", "msg!(", "trc("] {
                for (i, _) in code.match_indices(call) {
                    if code[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    let Some((first, rest)) = literal(&code[i + call.len()..]) else { continue };
                    if call == "trc(" {
                        let rest = rest.trim_start().strip_prefix(',').unwrap();
                        found.insert((first, literal(rest).unwrap().0));
                    } else {
                        found.insert((String::new(), first));
                    }
                }
            }
        }
    }
}

fn placeholders(text: &str) -> Vec<&str> {
    let mut all: Vec<_> =
        text.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(name, _)| name)).collect();
    all.sort();
    all
}

#[test]
fn catalogues_are_complete() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = BTreeSet::new();
    for entry in std::fs::read_dir(here.parent().unwrap()).unwrap() {
        let dir = entry.unwrap().path();
        if dir != here && dir.join("src").is_dir() {
            collect(&dir.join("src"), &mut found);
        }
    }
    assert!(found.len() > 500, "only {} texts found", found.len());

    for entry in std::fs::read_dir(here.join("po")).unwrap() {
        let path = entry.unwrap().path();
        let catalogue = rustlook_i18n::parse_po(&std::fs::read_to_string(&path).unwrap());
        let missing: Vec<_> = found.iter().filter(|k| !catalogue.contains_key(*k)).collect();
        assert!(missing.is_empty(), "{}: missing {missing:#?}", path.display());
        let unused: Vec<_> = catalogue.keys().filter(|k| !found.contains(*k)).collect();
        assert!(unused.is_empty(), "{}: unused {unused:#?}", path.display());
        for ((_, text), translation) in &catalogue {
            assert_eq!(placeholders(text), placeholders(translation), "{text:?}");
        }
    }
}
