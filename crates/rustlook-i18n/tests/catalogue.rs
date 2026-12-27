// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks the catalogues against the translatable texts in the source code:
//!
//! - `rustlook.pot`, the template of the translators, is up to date. To update it:
//!   `UPDATE_POT=1 cargo test -p rustlook-i18n`.
//! - The Spanish catalogue is complete and has no leftovers. The other languages are
//!   translated at their own pace.
//! - Every translation has the placeholders of its text.

use std::collections::HashMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};

/// Context (empty in most texts) and English text.
type Key = (String, String);

/// Texts in the order in which they appear in the source code.
#[derive(Default)]
struct Texts {
    all: Vec<Text>,
    index: HashMap<Key, usize>,
}

struct Text {
    key: Key,
    files: Vec<String>,
    /// It is used with `trf!`, so its braces are placeholders.
    values: bool,
}

impl Texts {
    fn add(&mut self, key: Key, file: &str, values: bool) {
        let i = *self.index.entry(key.clone()).or_insert_with(|| {
            self.all.push(Text { key, files: Vec::new(), values: false });
            self.all.len() - 1
        });
        let text = &mut self.all[i];
        text.values |= values;
        if !text.files.iter().any(|f| f == file) {
            text.files.push(file.to_string());
        }
    }
}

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

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> =
        std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    paths
}

fn collect(crates: &Path, dir: &Path, found: &mut Texts) {
    for path in sorted_entries(dir) {
        if path.is_dir() {
            collect(crates, &path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let code = std::fs::read_to_string(&path).unwrap();
            let file = path.strip_prefix(crates).unwrap().to_str().unwrap().replace('\\', "/");
            let mut calls: Vec<(usize, &str)> = ["tr(", "trf!(", "msg!(", "trc("]
                .into_iter()
                .flat_map(|call| code.match_indices(call))
                .collect();
            calls.sort();
            for (i, call) in calls {
                if code[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let Some((first, rest)) = literal(&code[i + call.len()..]) else { continue };
                let key = if call == "trc(" {
                    let rest = rest.trim_start().strip_prefix(',').unwrap();
                    (first, literal(rest).unwrap().0)
                } else {
                    (String::new(), first)
                };
                found.add(key, &file, call == "trf!(");
            }
        }
    }
}

fn texts() -> Texts {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates = here.parent().unwrap();
    let mut found = Texts::default();
    for dir in sorted_entries(crates) {
        if dir != here && dir.join("src").is_dir() {
            collect(crates, &dir.join("src"), &mut found);
        }
    }
    assert!(found.all.len() > 500, "only {} texts found", found.all.len());
    found
}

fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '"' | '\\' => out.extend(['\\', c]),
            c => out.push(c),
        }
    }
    out + "\""
}

fn template(texts: &Texts) -> String {
    let mut out = String::from(
        "# Texts of Rustlook to translate. Generated: do not edit it by hand.\n\
         # SPDX-License-Identifier: GPL-3.0-or-later\n\
         msgid \"\"\n\
         msgstr \"\"\n\
         \"Project-Id-Version: rustlook\\n\"\n\
         \"Report-Msgid-Bugs-To: https://github.com/valenciaj/Rustlook/issues\\n\"\n\
         \"MIME-Version: 1.0\\n\"\n\
         \"Content-Type: text/plain; charset=UTF-8\\n\"\n\
         \"Content-Transfer-Encoding: 8bit\\n\"\n",
    );
    for Text { key: (context, text), files, values } in &texts.all {
        out.push('\n');
        for file in files {
            writeln!(out, "#: {file}").unwrap();
        }
        // The placeholders of `trf!` look like Python's, and translation tools check those.
        if *values {
            out.push_str("#, python-brace-format\n");
        }
        if !context.is_empty() {
            writeln!(out, "msgctxt {}", quoted(context)).unwrap();
        }
        writeln!(out, "msgid {}\nmsgstr \"\"", quoted(text)).unwrap();
    }
    out
}

fn placeholders(text: &str) -> Vec<&str> {
    let mut all: Vec<_> =
        text.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(name, _)| name)).collect();
    all.sort();
    all
}

fn po() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("po")
}

fn read(path: &Path) -> rustlook_i18n::Catalogue {
    rustlook_i18n::parse_po(&std::fs::read_to_string(path).unwrap())
}

#[test]
fn template_is_up_to_date() {
    let path = po().join("rustlook.pot");
    let expected = template(&texts());
    if std::env::var_os("UPDATE_POT").is_some() {
        std::fs::write(&path, &expected).unwrap();
    }
    let current = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
    assert!(
        current == expected,
        "po/rustlook.pot is out of date. Run: UPDATE_POT=1 cargo test -p rustlook-i18n"
    );
}

#[test]
fn spanish_is_complete() {
    let found = texts();
    let catalogue = read(&po().join("es.po"));
    let missing: Vec<_> =
        found.all.iter().map(|t| &t.key).filter(|k| !catalogue.contains_key(*k)).collect();
    assert!(missing.is_empty(), "es.po: missing {missing:#?}");
    let unused: Vec<_> = catalogue.keys().filter(|k| !found.index.contains_key(*k)).collect();
    assert!(unused.is_empty(), "es.po: unused {unused:#?}");
}

#[test]
fn translations_keep_the_placeholders() {
    for path in sorted_entries(&po()) {
        if path.extension().is_some_and(|e| e == "po") {
            for ((_, text), translation) in &read(&path) {
                let file = path.display();
                assert_eq!(placeholders(text), placeholders(translation), "{file}: {text:?}");
            }
        }
    }
}
