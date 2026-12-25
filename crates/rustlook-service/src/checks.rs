// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks before sending that need no window: spelling and forgotten attachments.

use crate::{Result, Service};
use rustlook_core::OutgoingMessage;
use rustlook_core::attachment_reminder::mention;
use rustlook_spell::{Available, Dictionary, Speller};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

/// Where the dictionaries are, and the ones already read.
#[derive(Default)]
pub(crate) struct Spelling {
    /// Data folders and the system's languages, which the application knows.
    sources: RwLock<(Vec<PathBuf>, Vec<String>)>,
    loaded: Mutex<HashMap<String, Arc<Dictionary>>>,
}

/// An installed dictionary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DictionaryInfo {
    pub code: String,
    /// Name of the language, in that language.
    pub name: String,
    /// It is used when no languages are asked for.
    pub in_use: bool,
}

/// A misspelled word. Positions are in characters, not bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Misspelling {
    pub start: usize,
    pub end: usize,
    pub word: String,
    pub suggestions: Vec<String>,
}

impl Service {
    /// Folders with dictionaries and languages of the system, in order of preference.
    pub fn set_spelling_sources(&self, data_dirs: Vec<PathBuf>, locales: Vec<String>) {
        *self.spelling.sources.write().unwrap_or_else(|e| e.into_inner()) = (data_dirs, locales);
    }

    /// Installed dictionaries, and the codes of those in use.
    fn installed(&self) -> (Vec<Available>, Vec<String>) {
        let sources = self.spelling.sources.read().unwrap_or_else(|e| e.into_inner());
        let available = rustlook_spell::find(&sources.0);
        let codes =
            rustlook_spell::pick(&available, &self.settings().spelling.languages, &sources.1);
        (available, codes)
    }

    pub fn dictionaries(&self) -> Vec<DictionaryInfo> {
        let (available, in_use) = self.installed();
        available
            .iter()
            .map(|a| DictionaryInfo {
                code: a.code.clone(),
                name: rustlook_spell::language_name(&a.code, &available),
                in_use: in_use.contains(&a.code),
            })
            .collect()
    }

    /// Misspelled words of a message, with up to `max` corrections each. `languages`: codes of
    /// the dictionaries (`None`: those in use). Reading a dictionary takes a moment: do not call
    /// it from an async task.
    pub fn check_spelling(
        &self,
        text: &str,
        languages: Option<&[String]>,
        max: usize,
    ) -> Result<Vec<Misspelling>> {
        let (available, in_use) = self.installed();
        let mut dictionaries = Vec::new();
        for code in languages.unwrap_or(&in_use) {
            let found = available.iter().find(|a| a.code == *code).ok_or_else(|| {
                rustlook_core::Error::Invalid(rustlook_i18n::trf!(
                    "the dictionary {code} is not installed",
                    code = code
                ))
            })?;
            let mut loaded = self.spelling.loaded.lock().unwrap_or_else(|e| e.into_inner());
            let dictionary = match loaded.get(code) {
                Some(d) => d.clone(),
                None => {
                    let d = Arc::new(
                        rustlook_spell::load(found)
                            .map_err(|e| crate::Error::Action(e.to_string()))?,
                    );
                    loaded.insert(code.clone(), d.clone());
                    d
                }
            };
            dictionaries.push(dictionary);
        }
        let mut speller = Speller::new(dictionaries, self.settings().spelling.words);
        Ok(speller
            .errors(text)
            .into_iter()
            .map(|w| Misspelling {
                suggestions: speller.suggest(&w.text, max),
                start: w.start,
                end: w.end,
                word: w.text,
            })
            .collect())
    }

    /// The word that mentions an attachment, if the message has neither files nor links to files
    /// (and the warning is on).
    pub fn forgotten_attachment(&self, out: &OutgoingMessage) -> Option<String> {
        let c = self.settings().compose;
        // Images embedded in the text are not what is missing.
        if !c.attachment_reminder || out.attachments.iter().any(|a| a.content_id.is_none()) {
            return None;
        }
        let word = mention(&out.subject, &out.body_text, &c.attachment_words)?;
        // Files sent as links (S3 storage) count as attached.
        let shared = self.store().shared_files().unwrap_or_default();
        (!shared.iter().any(|f| out.body_text.contains(&f.url))).then_some(word)
    }
}
