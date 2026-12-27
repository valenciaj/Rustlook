// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading of gettext catalogues. `build.rs` uses this file too.

use std::collections::HashMap;

/// Translations by (context, English text). The context is empty in most of them.
pub type Catalogue = HashMap<(String, String), String>;

/// Reads a catalogue in gettext's PO format (without plurals). Texts without a translation, or
/// with one marked as `fuzzy` (a guess that nobody has reviewed), are left out.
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
    let mut fuzzy = false;
    let mut finish = |entry: &mut [String; 3], fuzzy: bool| {
        let [context, id, text] = std::mem::take(entry);
        // The entry with an empty id is the catalogue's header.
        if !id.is_empty() && !text.is_empty() && !fuzzy {
            out.insert((context, id), text);
        }
    };
    for line in po.lines().map(str::trim) {
        let flags = line.strip_prefix("#,");
        let (starts, quoted) = if let Some(r) = line.strip_prefix("msgctxt ") {
            (Some(Field::Context), r)
        } else if let Some(r) = line.strip_prefix("msgid ") {
            (Some(Field::Id), r)
        } else if let Some(r) = line.strip_prefix("msgstr ") {
            (Some(Field::Text), r)
        } else {
            (None, line)
        };
        // After a msgstr, the flags, a msgctxt or a msgid open the next entry.
        if field == Some(Field::Text)
            && (flags.is_some() || matches!(starts, Some(Field::Context | Field::Id)))
        {
            finish(&mut entry, fuzzy);
            fuzzy = false;
            field = None;
        }
        if let Some(flags) = flags {
            fuzzy |= flags.split(',').any(|f| f.trim() == "fuzzy");
        }
        field = starts.or(field);
        if let (Some(f), Some(text)) =
            (field, quoted.strip_prefix('"').and_then(|q| q.strip_suffix('"')))
        {
            unescape(text, &mut entry[f as usize]);
        }
    }
    finish(&mut entry, fuzzy);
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

    #[test]
    fn leaves_out_fuzzy_and_obsolete_translations() {
        let c = parse_po(
            "#, fuzzy\nmsgid \"\"\nmsgstr \"Language: es\\n\"\n\nmsgid \"One\"\nmsgstr \"Uno\"\n\n\
             #: a.rs\n#, fuzzy, python-brace-format\n#| msgid \"Two\"\nmsgid \"Two {n}\"\n\
             msgstr \"Dos\"\n\n#, python-brace-format\nmsgid \"Three {n}\"\nmsgstr \"Tres {n}\"\n\n\
             #~ msgid \"Four\"\n#~ msgstr \"Cuatro\"\n",
        );
        let mut texts: Vec<_> = c.values().map(String::as_str).collect();
        texts.sort();
        assert_eq!(texts, ["Tres {n}", "Uno"]);
    }
}
