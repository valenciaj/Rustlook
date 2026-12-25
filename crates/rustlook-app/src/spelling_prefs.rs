// SPDX-License-Identifier: GPL-3.0-or-later
//! Preferences → General → Spelling: the `[spelling]` section of config.toml.

use crate::icons::RowIcon;
use crate::spelling;
use adw::prelude::*;
use rustlook_core::config::{Config, SpellingConfig};
use rustlook_i18n::{tr, trf};
use std::cell::RefCell;
use std::rc::Rc;

pub struct SpellingPrefs {
    pub group: adw::PreferencesGroup,
    enabled: adw::SwitchRow,
    /// Code of each installed dictionary and its row.
    languages: Vec<(String, adw::SwitchRow)>,
    /// Dictionaries in use when the page was opened.
    in_use: Vec<String>,
    words: Rc<RefCell<Vec<String>>>,
}

impl SpellingPrefs {
    pub fn build(c: &Config) -> Self {
        let SpellingConfig { enabled, languages, words } = &c.spelling;
        let group = adw::PreferencesGroup::builder().title(tr("Spelling")).build();
        let enabled = adw::SwitchRow::builder()
            .title(tr("Check spelling while writing"))
            .subtitle(tr("Right-click an underlined word to correct it"))
            .active(*enabled)
            .build()
            .with_icon("tools-check-spelling-symbolic");
        group.add(&enabled);

        let available = spelling::available();
        let in_use = spelling::languages(&available, languages);
        let rows: Vec<(String, adw::SwitchRow)> = available
            .iter()
            .map(|a| {
                let row = adw::SwitchRow::builder()
                    .title(rustlook_spell::language_name(&a.code, &available))
                    .active(in_use.contains(&a.code))
                    .build();
                (a.code.clone(), row)
            })
            .collect();
        let list = adw::ExpanderRow::builder()
            .title(tr("Languages"))
            .subtitle(if rows.is_empty() {
                tr("No dictionaries installed. Install a package such as hunspell-en-us.")
            } else {
                tr("A word is right if any of the chosen languages has it")
            })
            .enable_expansion(!rows.is_empty())
            .build()
            .with_icon("preferences-desktop-locale-symbolic");
        for (_, row) in &rows {
            list.add_row(row);
        }
        group.add(&list);

        let words = Rc::new(RefCell::new(words.clone()));
        let own = adw::ExpanderRow::builder()
            .title(tr("My dictionary"))
            .build()
            .with_icon("accessories-dictionary-symbolic");
        let add = adw::EntryRow::builder()
            .title(tr("Add a word"))
            .show_apply_button(true)
            .build()
            .with_icon("list-add-symbolic");
        own.add_row(&add);
        for w in words.borrow().iter() {
            add_word(&own, &words, w);
        }
        count(&own, &words);
        {
            let (own, words) = (own.downgrade(), words.clone());
            add.connect_apply(move |row| {
                let word = row.text().trim().to_string();
                row.set_text("");
                let Some(own) = own.upgrade() else { return };
                if !word.is_empty() && !words.borrow().contains(&word) {
                    words.borrow_mut().push(word.clone());
                    add_word(&own, &words, &word);
                    count(&own, &words);
                }
            });
        }
        group.add(&own);

        let sync = {
            let (list, own, any) = (list.clone(), own.clone(), !rows.is_empty());
            move |on: bool| {
                list.set_sensitive(on && any);
                own.set_sensitive(on);
            }
        };
        sync(enabled.is_active());
        enabled.connect_active_notify(move |s| sync(s.is_active()));
        Self { group, enabled, languages: rows, in_use, words }
    }

    pub fn apply(&self, c: &mut Config) {
        c.spelling.enabled = self.enabled.is_active();
        let chosen: Vec<String> = self
            .languages
            .iter()
            .filter(|(_, row)| row.is_active())
            .map(|(code, _)| code.clone())
            .collect();
        // If untouched, the setting is kept: it may be "the system's language", or name a
        // dictionary that is not installed on this computer.
        let same =
            chosen.len() == self.in_use.len() && chosen.iter().all(|l| self.in_use.contains(l));
        if !same {
            c.spelling.languages = chosen;
        }
        c.spelling.words = self.words.borrow().clone();
    }
}

fn count(own: &adw::ExpanderRow, words: &RefCell<Vec<String>>) {
    let subtitle = match words.borrow().len() {
        0 => tr("Words you add are never marked").to_string(),
        n => trf!("Words: {n}", n = n),
    };
    own.set_subtitle(&subtitle);
}

/// Row of a word, with its button to remove it.
fn add_word(own: &adw::ExpanderRow, words: &Rc<RefCell<Vec<String>>>, word: &str) {
    let row = adw::ActionRow::builder().title(word).use_markup(false).build();
    let remove = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text(tr("Remove"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let (own2, row2, words, word) =
        (own.downgrade(), row.downgrade(), words.clone(), word.to_string());
    remove.connect_clicked(move |_| {
        words.borrow_mut().retain(|w| *w != word);
        if let (Some(own), Some(row)) = (own2.upgrade(), row2.upgrade()) {
            own.remove(&row);
            count(&own, &words);
        }
    });
    row.add_suffix(&remove);
    own.add_row(&row);
}
