// SPDX-License-Identifier: GPL-3.0-or-later
//! Translation of the texts shown to the user.
//!
//! The source code is written in English. Each other language has a gettext catalogue in
//! `po/<language>.po`, built into the binary. The language is taken from the system, with
//! the usual variables (`LC_ALL`, `LC_MESSAGES`, `LANG` and `LANGUAGE`). A text without a
//! translation is shown in English.
//!
//! - [`tr`]: a fixed text.
//! - [`trc`]: a fixed text that needs a context, because English uses the same word twice.
//! - [`trf!`]: a text with values, in the style of `format!`.
//! - [`msg!`]: marks a text in a constant; it is translated later with [`tr`].

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;

const SPANISH: &str = include_str!("../po/es.po");

/// Languages with a catalogue, besides English.
const CATALOGUES: [(&str, &str); 1] = [("es", SPANISH)];

struct Current {
    language: &'static str,
    texts: Catalogue,
}

/// Translations by (context, English text). The context is empty in most of them.
pub type Catalogue = HashMap<(String, String), String>;

static CURRENT: LazyLock<Current> = LazyLock::new(|| {
    let language = pick_language(|name| {
        std::env::var(name).ok().or_else(|| if name == "LANG" { system_locale() } else { None })
    });
    let texts = CATALOGUES
        .iter()
        .find(|(code, _)| *code == language)
        .map(|(_, po)| parse_po(po))
        .unwrap_or_default();
    Current { language, texts }
});

/// Code of the language in use (`en`, `es`...).
pub fn language() -> &'static str {
    CURRENT.language
}

/// Translates a fixed text.
pub fn tr(text: &'static str) -> &'static str {
    lookup("", text)
}

/// Translates a fixed text that has a context (`msgctxt` in the catalogue).
pub fn trc(context: &'static str, text: &'static str) -> &'static str {
    lookup(context, text)
}

fn lookup(context: &str, text: &'static str) -> &'static str {
    let current: &'static Current = &CURRENT;
    if current.texts.is_empty() {
        return text;
    }
    current.texts.get(&(context.to_string(), text.to_string())).map(String::as_str).unwrap_or(text)
}

/// Marks a text for translation without translating it (for constants).
#[macro_export]
macro_rules! msg {
    ($text:literal) => {
        $text
    };
}

/// Translates a text and fills in its values: `trf!("{n} messages in {}", folder, n = n)`.
///
/// Accepts `{}`, `{0}` and `{name}`. Names are always passed explicitly and there are no
/// format specifiers (`{:02}`): pass the value already formatted.
#[macro_export]
macro_rules! trf {
    (@args [$($done:tt)*]) => { &[$($done)*] };
    (@args [$($done:tt)*] $name:ident = $value:expr $(, $($rest:tt)*)?) => {
        $crate::trf!(@args [$($done)* (stringify!($name), &$value),] $($($rest)*)?)
    };
    (@args [$($done:tt)*] $value:expr $(, $($rest:tt)*)?) => {
        $crate::trf!(@args [$($done)* ("", &$value),] $($($rest)*)?)
    };
    ($text:literal $(, $($args:tt)*)?) => {
        $crate::fill($crate::tr($text), $crate::trf!(@args [] $($($args)*)?))
    };
}

/// Replaces the placeholders of `text`. Used by [`trf!`].
pub fn fill(text: &str, args: &[(&str, &dyn Display)]) -> String {
    let positional: Vec<&dyn Display> =
        args.iter().filter(|(name, _)| name.is_empty()).map(|(_, value)| *value).collect();
    let mut out = String::with_capacity(text.len() + 16);
    let mut next = 0;
    let mut rest = text;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let brace = &rest[i..i + 1];
        rest = &rest[i + 1..];
        // "{{" and "}}" are literal braces.
        if let Some(after) = rest.strip_prefix(brace) {
            out.push_str(brace);
            rest = after;
            continue;
        }
        let Some(end) = rest.find('}').filter(|_| brace == "{") else {
            out.push_str(brace);
            continue;
        };
        let key = &rest[..end];
        let value = if key.is_empty() {
            next += 1;
            positional.get(next - 1)
        } else if let Ok(n) = key.parse::<usize>() {
            positional.get(n)
        } else {
            args.iter().find(|(name, _)| *name == key).map(|(_, value)| value)
        };
        match value {
            Some(value) => out.push_str(&value.to_string()),
            None => {
                debug_assert!(false, "no value for {{{key}}} in {text:?}");
                out.push_str(&format!("{{{key}}}"));
            }
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The system's language where desktop apps do not get it in `LANG`.
#[cfg(not(target_os = "linux"))]
fn system_locale() -> Option<String> {
    sys_locale::get_locale()
}

#[cfg(target_os = "linux")]
fn system_locale() -> Option<String> {
    None
}

/// Chooses the language as gettext does: the locale comes from `LC_ALL`, `LC_MESSAGES` or
/// `LANG`; `LANGUAGE` lists preferences, except in the C locale.
fn pick_language(var: impl Fn(&str) -> Option<String>) -> &'static str {
    let set = |name: &str| var(name).filter(|v| !v.is_empty());
    let locale = set("LC_ALL").or_else(|| set("LC_MESSAGES")).or_else(|| set("LANG"));
    let Some(locale) = locale.filter(|l| !matches!(code(l), "C" | "POSIX")) else {
        return "en";
    };
    let wanted = set("LANGUAGE").unwrap_or_default();
    for candidate in wanted.split(':').filter(|l| !l.is_empty()).chain([locale.as_str()]) {
        match code(candidate) {
            "en" => return "en",
            c => {
                if let Some((known, _)) = CATALOGUES.iter().find(|(known, _)| *known == c) {
                    return known;
                }
            }
        }
    }
    "en"
}

/// `es_ES.UTF-8@euro` or `es-ES` → `es`.
fn code(locale: &str) -> &str {
    locale.split(['_', '-', '.', '@']).next().unwrap_or_default()
}

/// Reads a catalogue in gettext's PO format (without plurals).
pub fn parse_po(po: &str) -> Catalogue {
    #[derive(Clone, Copy, PartialEq)]
    enum Field {
        Context,
        Id,
        Text,
    }
    let mut out = Catalogue::new();
    let mut entry = [String::new(), String::new(), String::new()];
    let mut field = None;
    let mut finish = |entry: &mut [String; 3]| {
        let [context, id, text] = std::mem::take(entry);
        // The entry with an empty id is the catalogue's header.
        if !id.is_empty() && !text.is_empty() {
            out.insert((context, id), text);
        }
    };
    for line in po.lines().map(str::trim) {
        let (starts, quoted) = if let Some(r) = line.strip_prefix("msgctxt ") {
            (Some(Field::Context), r)
        } else if let Some(r) = line.strip_prefix("msgid ") {
            (Some(Field::Id), r)
        } else if let Some(r) = line.strip_prefix("msgstr ") {
            (Some(Field::Text), r)
        } else {
            (None, line)
        };
        // After a msgstr, a msgctxt or msgid opens the next entry.
        if field == Some(Field::Text) && matches!(starts, Some(Field::Context | Field::Id)) {
            finish(&mut entry);
        }
        field = starts.or(field);
        if let (Some(f), Some(text)) =
            (field, quoted.strip_prefix('"').and_then(|q| q.strip_suffix('"')))
        {
            unescape(text, &mut entry[f as usize]);
        }
    }
    finish(&mut entry);
    out
}

fn unescape(text: &str, out: &mut String) {
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(vars: &[(&str, &str)]) -> &'static str {
        pick_language(|n| vars.iter().find(|(k, _)| *k == n).map(|(_, v)| v.to_string()))
    }

    #[test]
    fn language_from_the_environment() {
        assert_eq!(pick(&[]), "en");
        assert_eq!(pick(&[("LANG", "es_ES.UTF-8")]), "es");
        assert_eq!(pick(&[("LANG", "es")]), "es");
        assert_eq!(pick(&[("LANG", "es-ES")]), "es");
        assert_eq!(pick(&[("LANG", "de_DE.UTF-8")]), "en");
        assert_eq!(pick(&[("LC_ALL", "en_GB.UTF-8"), ("LANG", "es_ES.UTF-8")]), "en");
        assert_eq!(pick(&[("LC_ALL", ""), ("LANG", "es_MX.UTF-8")]), "es");
        assert_eq!(pick(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "ca:es:en")]), "es");
        assert_eq!(pick(&[("LANG", "es_ES.UTF-8"), ("LANGUAGE", "en:es")]), "en");
        assert_eq!(pick(&[("LANG", "C.UTF-8"), ("LANGUAGE", "es")]), "en");
    }

    #[test]
    fn fills_in_values() {
        assert_eq!(trf!("{} of {}", 1, "x"), "1 of x");
        assert_eq!(trf!("{1} {0} {name}", 1, name = "n", 2), "2 1 n");
        assert_eq!(trf!("no values {{x}}"), "no values {x}");
        // A value with braces is not interpreted again.
        assert_eq!(trf!("<{a}>", a = "{b}"), "<{b}>");
    }

    #[test]
    fn reads_po() {
        let c = parse_po(
            "msgid \"\"\nmsgstr \"Language: es\\n\"\n\n# note\nmsgid \"One\\n\"\n\"two\"\n\
             msgstr \"Uno\\n\"\n\"\\\"dos\\\"\"\n\nmsgctxt \"short\"\nmsgid \"Inbox\"\n\
             msgstr \"Entrada\"\n\nmsgid \"Missing\"\nmsgstr \"\"\n",
        );
        assert_eq!(c.len(), 2);
        assert_eq!(c[&(String::new(), "One\ntwo".into())], "Uno\n\"dos\"");
        assert_eq!(c[&("short".into(), "Inbox".into())], "Entrada");
    }
}
