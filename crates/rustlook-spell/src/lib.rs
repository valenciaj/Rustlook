// SPDX-License-Identifier: GPL-3.0-or-later
//! Spelling checker with Hunspell dictionaries (`xx_YY.aff` and `xx_YY.dic`).
//!
//! It knows nothing about the interface: [`find`] lists the installed dictionaries, [`load`]
//! reads one, and a [`Speller`] checks text and suggests corrections. A word is right if any of
//! the chosen languages accepts it, so messages that mix two languages work.

mod text;

pub use text::{Word, words};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("{0}: {1}")]
    Parse(PathBuf, String),
}

/// An installed dictionary that has not been read yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Available {
    /// Language and region: `es_ES`, `en_US`...
    pub code: String,
    aff: PathBuf,
    dic: PathBuf,
}

/// A dictionary in memory.
pub struct Dictionary {
    code: String,
    inner: spellbook::Dictionary,
}

/// Dictionaries in the data folders `data_dirs` (`/usr/share`, `~/.local/share`...), by code.
/// If one is in several folders, the first folder wins.
pub fn find(data_dirs: &[PathBuf]) -> Vec<Available> {
    let mut found: Vec<Available> = Vec::new();
    for dir in data_dirs {
        for sub in ["hunspell", "myspell/dicts", "myspell"] {
            let Ok(entries) = std::fs::read_dir(dir.join(sub)) else { continue };
            for dic in entries.flatten().map(|e| e.path()) {
                // Debian links every Spanish-speaking country to `es_ES`: it is a single one.
                let dic = dic.canonicalize().unwrap_or(dic);
                let aff = dic.with_extension("aff");
                let Some(name) = dic.file_stem().and_then(|s| s.to_str()) else { continue };
                // Hyphenation patterns (`hyph_es.dic`) have the same extension.
                if dic.extension().is_none_or(|e| e != "dic")
                    || name.starts_with("hyph_")
                    || !aff.is_file()
                {
                    continue;
                }
                let code = name.replace('-', "_");
                if !found.iter().any(|a| a.code == code) {
                    found.push(Available { code, aff, dic });
                }
            }
        }
    }
    found.sort_by(|a, b| a.code.cmp(&b.code));
    found
}

/// Reads a dictionary. It takes a moment: do not call it from the interface thread.
pub fn load(available: &Available) -> Result<Dictionary, Error> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| Error::Read(p.into(), e));
    let aff = read(&available.aff)?;
    let encoding = declared_encoding(&aff);
    let (aff, _, _) = encoding.decode(&aff);
    let dic = read(&available.dic)?;
    let (dic, _, _) = encoding.decode(&dic);
    let inner = spellbook::Dictionary::new(&aff, &dic)
        .map_err(|e| Error::Parse(available.aff.clone(), e.to_string()))?;
    Ok(Dictionary { code: available.code.clone(), inner })
}

/// Encoding in the `SET` line of an `.aff` file, which also applies to its `.dic`.
fn declared_encoding(aff: &[u8]) -> &'static encoding_rs::Encoding {
    let name = aff
        .split(|b| *b == b'\n')
        .find_map(|l| l.strip_prefix(b"\xef\xbb\xbf").unwrap_or(l).strip_prefix(b"SET "))
        .map(|n| String::from_utf8_lossy(n).trim().to_ascii_lowercase());
    // Hunspell writes "ISO8859-1" and "microsoft-cp1251"; the standard names differ a little.
    let name = match name.as_deref() {
        Some(n) if n.starts_with("iso8859") => n.replacen("iso8859", "iso-8859", 1),
        Some(n) if n.starts_with("microsoft-cp") => n.replacen("microsoft-cp", "windows-", 1),
        Some(n) => n.to_string(),
        // Hunspell's default.
        None => "iso-8859-1".to_string(),
    };
    encoding_rs::Encoding::for_label(name.as_bytes()).unwrap_or(encoding_rs::UTF_8)
}

/// Dictionaries to use: the `chosen` ones that are installed or, if none was chosen, the one
/// that best fits the system's `locales`, in order of preference (`es_ES`, `es`...).
pub fn pick(available: &[Available], chosen: &[String], locales: &[String]) -> Vec<String> {
    if !chosen.is_empty() {
        return chosen
            .iter()
            .filter(|c| available.iter().any(|a| a.code == **c))
            .cloned()
            .collect();
    }
    let codes: Vec<&str> = available.iter().map(|a| a.code.as_str()).collect();
    for locale in locales {
        // "es_ES.UTF-8@euro" -> "es_ES"
        let locale = locale.split(['.', '@']).next().unwrap_or_default().replace('-', "_");
        let language = locale.split('_').next().unwrap_or_default();
        if language.is_empty() || language == "C" || language == "POSIX" {
            continue;
        }
        let home = match language {
            "en" => "en_US".to_string(),
            l => format!("{l}_{}", l.to_uppercase()),
        };
        let best = [locale.as_str(), home.as_str(), language]
            .into_iter()
            .find(|c| codes.contains(c))
            .or_else(|| codes.iter().copied().find(|c| c.split('_').next() == Some(language)));
        if let Some(code) = best {
            return vec![code.to_string()];
        }
    }
    Vec::new()
}

/// Name of a language, in that language: `Español`. The region is added if `available` has the
/// same language for several: `English (GB)`. An unknown one is shown by its code.
pub fn language_name(code: &str, available: &[Available]) -> String {
    let (language, region) = code.split_once('_').unwrap_or((code, ""));
    let name = match language {
        "an" => "Aragonés",
        "ar" => "العربية",
        "ast" => "Asturianu",
        "bg" => "Български",
        "br" => "Brezhoneg",
        "ca" => "Català",
        "cs" => "Čeština",
        "da" => "Dansk",
        "de" => "Deutsch",
        "el" => "Ελληνικά",
        "en" => "English",
        "eo" => "Esperanto",
        "es" => "Español",
        "et" => "Eesti",
        "eu" => "Euskara",
        "fr" => "Français",
        "gl" => "Galego",
        "he" => "עברית",
        "hr" => "Hrvatski",
        "hu" => "Magyar",
        "it" => "Italiano",
        "lt" => "Lietuvių",
        "lv" => "Latviešu",
        "nb" => "Norsk bokmål",
        "nl" => "Nederlands",
        "nn" => "Norsk nynorsk",
        "oc" => "Occitan",
        "pl" => "Polski",
        "pt" => "Português",
        "ro" => "Română",
        "ru" => "Русский",
        "sk" => "Slovenčina",
        "sl" => "Slovenščina",
        "sr" => "Српски",
        "sv" => "Svenska",
        "tr" => "Türkçe",
        "uk" => "Українська",
        _ => return code.to_string(),
    };
    let same = |a: &&Available| a.code.split('_').next() == Some(language);
    let only_one = available.iter().filter(same).count() < 2;
    if region.is_empty() || only_one {
        name.into()
    } else {
        format!("{name} ({})", region.replace('_', ", "))
    }
}

/// Checks words against several dictionaries and the user's own words.
#[derive(Default)]
pub struct Speller {
    dictionaries: Vec<Arc<Dictionary>>,
    /// Words the user has accepted, in lower case.
    own: HashSet<String>,
    /// Words already checked: messages repeat many.
    seen: HashMap<String, bool>,
}

impl Speller {
    pub fn new(dictionaries: Vec<Arc<Dictionary>>, own: impl IntoIterator<Item = String>) -> Self {
        let own = own.into_iter().map(|w| normal(&w).to_lowercase()).collect();
        Self { dictionaries, own, seen: HashMap::new() }
    }

    /// Codes of the languages in use.
    pub fn languages(&self) -> impl Iterator<Item = &str> {
        self.dictionaries.iter().map(|d| d.code.as_str())
    }

    /// Accepts a word from now on, in any combination of upper and lower case.
    pub fn accept(&mut self, word: &str) {
        self.own.insert(normal(word).to_lowercase());
    }

    /// Without dictionaries, every word is right.
    pub fn is_correct(&mut self, word: &str) -> bool {
        if self.dictionaries.is_empty() {
            return true;
        }
        let word = normal(word);
        if self.own.contains(&word.to_lowercase()) {
            return true;
        }
        if let Some(known) = self.seen.get(&word) {
            return *known;
        }
        let ok = self.dictionaries.iter().any(|d| d.inner.check(&word));
        self.seen.insert(word, ok);
        ok
    }

    /// Misspelled words of a text, in order.
    pub fn errors(&mut self, text: &str) -> Vec<Word> {
        words(text).into_iter().filter(|w| !self.is_correct(&w.text)).collect()
    }

    /// Up to `max` corrections, taking turns between the languages.
    pub fn suggest(&self, word: &str, max: usize) -> Vec<String> {
        let word = normal(word);
        let lists: Vec<Vec<String>> = self
            .dictionaries
            .iter()
            .map(|d| {
                let mut list = Vec::new();
                d.inner.suggest(&word, &mut list);
                list
            })
            .collect();
        let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
        let mut out: Vec<String> = Vec::new();
        for s in (0..longest).flat_map(|i| lists.iter().filter_map(move |l| l.get(i))) {
            if out.len() < max && !out.contains(s) {
                out.push(s.clone());
            }
        }
        out
    }
}

/// Dictionaries only have the straight apostrophe.
fn normal(word: &str) -> String {
    word.trim().replace('’', "'")
}

#[cfg(test)]
mod tests;
