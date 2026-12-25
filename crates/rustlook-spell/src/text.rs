// SPDX-License-Identifier: GPL-3.0-or-later
//! Splits the text of a message into the words that are worth checking.

/// A word and where it is, counted in characters (as GTK does), not bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Words the sender has written. Leaves out what is not theirs or is not prose: quoted lines
/// (`> `) and the line that introduces them, the signature, addresses, links, file names, words
/// with digits and acronyms.
pub fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut offset = 0;
    let mut in_signature = false;
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        let content = line.trim_end_matches(['\n', '\r']);
        // A reply can have the quote below the signature, so the signature ends there.
        let quoted = content.starts_with('>');
        in_signature = !quoted && (in_signature || content == "-- ");
        let introduces_quote = content.trim_end().ends_with(':')
            && lines.peek().is_some_and(|next| next.starts_with('>'));
        if !quoted && !in_signature && !introduces_quote {
            line_words(content, offset, &mut out);
        }
        offset += line.chars().count();
    }
    out
}

fn line_words(line: &str, offset: usize, out: &mut Vec<Word>) {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        let end = (i..chars.len()).find(|&j| chars[j].is_whitespace()).unwrap_or(chars.len());
        if !is_technical(&chars[i..end]) {
            chunk_words(&chars[i..end], offset + i, out);
        }
        i = end;
    }
}

/// Addresses, links, paths, domains and file names: something between spaces that is not prose.
fn is_technical(chunk: &[char]) -> bool {
    let text: String = chunk.iter().collect();
    if text.contains(['@', '\\', '_', '~']) || text.contains("://") || text.starts_with('/') {
        return true;
    }
    // "example.com", "report.pdf"; but not "end.Another", where a space is missing.
    chunk.windows(3).any(|w| {
        w[1] == '.' && w[0].is_alphanumeric() && (w[2].is_lowercase() || w[2].is_numeric())
    })
}

fn chunk_words(chunk: &[char], offset: usize, out: &mut Vec<Word>) {
    let mut i = 0;
    while i < chunk.len() {
        if !is_word_char(chunk[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chunk.len()
            && (is_word_char(chunk[i])
                // An apostrophe inside the word: "don't", "l’amic".
                || (matches!(chunk[i], '\'' | '’')
                    && chunk.get(i + 1).is_some_and(|c| is_word_char(*c))))
        {
            i += 1;
        }
        let word = &chunk[start..i];
        let letters = word.iter().filter(|c| c.is_alphabetic()).count();
        let acronym = letters > 1 && !word.iter().any(|c| c.is_lowercase());
        if letters > 1 && !acronym && !word.iter().any(|c| c.is_numeric() || is_unspaced_script(*c))
        {
            out.push(Word { start: offset + start, end: offset + i, text: word.iter().collect() });
        }
    }
}

/// Letters, digits (so that "3rd" is a single word) and combining accents.
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || ('\u{300}'..='\u{36f}').contains(&c)
}

/// Thai, Chinese, Japanese and others are written without spaces: a run is not a word.
fn is_unspaced_script(c: char) -> bool {
    matches!(c, '\u{e00}'..='\u{eff}' | '\u{1780}'..='\u{17ff}' | '\u{3040}'..='\u{30ff}'
        | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}
