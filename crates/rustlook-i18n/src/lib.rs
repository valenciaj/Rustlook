// SPDX-License-Identifier: GPL-3.0-or-later
//! Translation of the texts shown to the user.
//!
//! The source code is written in English. Each other language has a gettext catalogue in
//! `po/<language>.po`; `build.rs` builds into the binary those that are translated enough.
//! The language is taken from the system, with the usual variables (`LC_ALL`, `LC_MESSAGES`,
//! `LANG` and `LANGUAGE`). A text without a translation is shown in English.
//!
//! - [`tr`]: a fixed text.
//! - [`trc`]: a fixed text that needs a context, because English uses the same word twice.
//! - [`trf!`]: a text with values, in the style of `format!`.
//! - [`msg!`]: marks a text in a constant; it is translated later with [`tr`].

use std::fmt::Display;
use std::sync::LazyLock;

mod po;

pub use po::{Catalogue, parse_po};

// `CATALOGUES`: code and contents of each catalogue, besides English.
include!(concat!(env!("OUT_DIR"), "/catalogues.rs"));

struct Current {
    language: &'static str,
    texts: Catalogue,
}

static CURRENT: LazyLock<Current> = LazyLock::new(|| {
    let known: Vec<&str> = CATALOGUES.iter().map(|(code, _)| *code).collect();
    let language = pick_language(&known, |name| {
        std::env::var(name).ok().or_else(|| if name == "LANG" { system_locale() } else { None })
    });
    let texts = CATALOGUES
        .iter()
        .find(|(code, _)| *code == language)
        .map(|(_, po)| parse_po(po))
        .unwrap_or_default();
    Current { language, texts }
});

/// Code of the language in use, as in the name of its catalogue (`en`, `es`, `pt_BR`...).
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
fn pick_language(known: &[&'static str], var: impl Fn(&str) -> Option<String>) -> &'static str {
    let set = |name: &str| var(name).filter(|v| !v.is_empty());
    let locale = set("LC_ALL").or_else(|| set("LC_MESSAGES")).or_else(|| set("LANG"));
    let Some(locale) = locale.filter(|l| !matches!(base(l), "C" | "POSIX")) else {
        return "en";
    };
    let wanted = set("LANGUAGE").unwrap_or_default();
    for candidate in wanted.split(':').filter(|l| !l.is_empty()).chain([locale.as_str()]) {
        if base(candidate) == "en" {
            return "en";
        }
        for code in codes(candidate) {
            if let Some(found) = known.iter().find(|k| **k == code) {
                return found;
            }
        }
    }
    "en"
}

/// Names that the catalogue of a locale can have, from the most to the least specific:
/// `pt-BR` → `pt_BR`, `pt`.
fn codes(locale: &str) -> Vec<String> {
    let full = locale.split(['.', '@']).next().unwrap_or_default().replace('-', "_");
    let language = base(locale);
    let mut codes = vec![full.clone()];
    // Chinese is translated by script, but Linux gives the country.
    if language == "zh" {
        let traditional = full.split('_').any(|p| matches!(p, "Hant" | "TW" | "HK" | "MO"));
        let simplified = full.split('_').any(|p| p == "Hans");
        codes.push(if traditional && !simplified { "zh_Hant" } else { "zh_Hans" }.to_string());
    }
    codes.push(language.to_string());
    codes
}

/// `es_ES.UTF-8@euro` or `es-ES` → `es`.
fn base(locale: &str) -> &str {
    locale.split(['_', '-', '.', '@']).next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(vars: &[(&str, &str)]) -> &'static str {
        let known = ["es", "pt_BR", "zh_Hans", "zh_Hant"];
        pick_language(&known, |n| vars.iter().find(|(k, _)| *k == n).map(|(_, v)| v.to_string()))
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
    fn language_with_country_or_script() {
        assert_eq!(pick(&[("LANG", "pt_BR.UTF-8")]), "pt_BR");
        assert_eq!(pick(&[("LANG", "pt-BR")]), "pt_BR");
        // As gettext does, the catalogue of another country is not used.
        assert_eq!(pick(&[("LANG", "pt_PT.UTF-8")]), "en");
        assert_eq!(pick(&[("LANG", "zh_CN.UTF-8")]), "zh_Hans");
        assert_eq!(pick(&[("LANG", "zh_TW.UTF-8")]), "zh_Hant");
        assert_eq!(pick(&[("LANG", "zh-Hant-HK")]), "zh_Hant");
        assert_eq!(pick(&[("LANG", "zh-Hans-HK")]), "zh_Hans");
    }

    #[test]
    fn fills_in_values() {
        assert_eq!(trf!("{} of {}", 1, "x"), "1 of x");
        assert_eq!(trf!("{1} {0} {name}", 1, name = "n", 2), "2 1 n");
        assert_eq!(trf!("no values {{x}}"), "no values {x}");
        // A value with braces is not interpreted again.
        assert_eq!(trf!("<{a}>", a = "{b}"), "<{b}>");
    }
}
