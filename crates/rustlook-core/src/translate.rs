// SPDX-License-Identifier: GPL-3.0-or-later
//! Splits a message into the texts to translate and puts it back together with their translation.
//!
//! The translator only sees text: inside a paragraph, each HTML tag is a numbered mark. The tags
//! of the result are always those of the original, so whoever translates (or a message that
//! tricks them) cannot add links, images or anything else.

use crate::rich::tag_end;

/// Tags that go inside a sentence. The rest separate texts.
const INLINE: &[&str] = &[
    "a", "abbr", "acronym", "b", "bdi", "bdo", "big", "cite", "code", "del", "dfn", "em", "font",
    "i", "img", "ins", "kbd", "label", "mark", "o:p", "q", "s", "samp", "small", "span", "strike",
    "strong", "sub", "sup", "time", "tt", "u", "var", "wbr",
];
/// Tags without an end.
const VOID: &[&str] = &["img", "wbr"];
/// What is inside is not shown as text.
const RAW: &[&str] = &["script", "style", "title", "template", "textarea", "noscript"];
/// How far back the start of a tag is looked for, so that a broken message does not take minutes.
const MAX_OPEN: usize = 64;

#[derive(Debug)]
enum Part {
    /// Goes as it is.
    Fixed(String),
    Text(Segment),
}

#[derive(Debug)]
struct Segment {
    source: String,
    /// Start and end of each numbered mark. `None`: plain text, without marks.
    tags: Option<Vec<(String, Option<String>)>>,
}

/// A text split into what is translated and what is not.
#[derive(Debug, Default)]
pub struct Document {
    parts: Vec<Part>,
}

#[derive(Clone, Copy)]
enum Token<'a> {
    Text(&'a str),
    Open(&'a str, &'a str),
    Close(&'a str, &'a str),
    Void(&'a str),
}

impl<'a> Token<'a> {
    fn raw(self) -> &'a str {
        match self {
            Token::Text(r) | Token::Open(_, r) | Token::Close(_, r) | Token::Void(r) => r,
        }
    }
}

fn is(list: &[&str], name: &str) -> bool {
    list.iter().any(|t| t.eq_ignore_ascii_case(name))
}

/// Length of the character reference (`&eacute;`, `&#233;`) at the start of `s`, if it is one.
fn entity(s: &str) -> Option<usize> {
    let rest = s.strip_prefix('&')?;
    let end = rest.bytes().take(33).position(|b| b == b';')?;
    let name = rest[..end].strip_prefix('#').unwrap_or(&rest[..end]);
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(end + 2)
}

/// Is there anything to translate? Not in numbers, blanks or an address on its own.
fn has_words(text: &str, html: bool) -> bool {
    let t = text.trim();
    if (t.starts_with("http://") || t.starts_with("https://")) && !t.contains(char::is_whitespace) {
        return false;
    }
    let mut i = 0;
    while let Some(c) = t[i..].chars().next() {
        match entity(&t[i..]).filter(|_| html) {
            Some(n) => {
                // The accented letters: `&eacute;`, but not `&nbsp;` or `&zwnj;`.
                let name = &t[i + 1..i + n - 1];
                let letter = ["acute", "grave", "circ", "uml", "tilde", "cedil", "slash", "ring"];
                if letter.iter().any(|l| name.len() == l.len() + 1 && name.ends_with(l)) {
                    return true;
                }
                i += n;
            }
            None if c.is_alphabetic() => return true,
            None => i += c.len_utf8(),
        }
    }
    false
}

/// Blanks at the start, text and blanks at the end.
fn split_blanks(s: &str) -> (&str, &str, &str) {
    let start = s.len() - s.trim_start().len();
    let end = start + s.trim().len();
    (&s[..start], &s[start..end], &s[end..])
}

impl Document {
    /// Plain text: each paragraph is a text.
    pub fn plain(text: &str) -> Self {
        let mut d = Self::default();
        let mut paragraph = String::new();
        for line in text.split_inclusive('\n') {
            if line.trim().is_empty() {
                d.paragraph(&std::mem::take(&mut paragraph));
                d.fixed(line);
            } else {
                paragraph.push_str(line);
            }
        }
        d.paragraph(&paragraph);
        d
    }

    fn paragraph(&mut self, text: &str) {
        if !has_words(text, false) {
            return self.fixed(text);
        }
        let (before, source, after) = split_blanks(text);
        self.fixed(before);
        self.parts.push(Part::Text(Segment { source: source.into(), tags: None }));
        self.fixed(after);
    }

    fn fixed(&mut self, s: &str) {
        match self.parts.last_mut() {
            Some(Part::Fixed(f)) => f.push_str(s),
            _ if s.is_empty() => {}
            _ => self.parts.push(Part::Fixed(s.into())),
        }
    }

    /// HTML: each paragraph, cell, line... is a text.
    pub fn html(html: &str) -> Self {
        let mut d = Self::default();
        let mut line: Vec<Token> = Vec::new();
        let mut pre = 0usize;
        let mut rest = html;
        while !rest.is_empty() {
            let after = rest.strip_prefix('<').unwrap_or_default();
            let is_tag = after.starts_with(|c: char| c.is_ascii_alphabetic() || c == '!')
                || after.starts_with('?')
                || after
                    .strip_prefix('/')
                    .is_some_and(|a| a.starts_with(|c: char| c.is_ascii_alphabetic()));
            if !is_tag {
                let from = usize::from(rest.starts_with('<'));
                let end = rest[from..].find('<').map_or(rest.len(), |i| i + from);
                let at = html.len() - rest.len();
                match line.last_mut() {
                    // A loose `<` does not end the text.
                    Some(Token::Text(t)) => *t = &html[at - t.len()..at + end],
                    _ => line.push(Token::Text(&rest[..end])),
                }
                rest = &rest[end..];
                continue;
            }
            let end = if rest.starts_with("<!--") {
                rest.find("-->").map(|i| i + 3)
            } else {
                tag_end(rest).map(|i| i + 1)
            };
            // A tag that never ends hides the rest.
            let Some(end) = end else {
                d.line(&std::mem::take(&mut line), pre > 0);
                d.fixed(rest);
                return d;
            };
            let (raw, next) = rest.split_at(end);
            rest = next;
            if raw.starts_with("<!--") {
                line.push(Token::Void(raw));
                continue;
            }
            let closes = after.starts_with('/');
            let name = after.trim_start_matches('/');
            let name = &name[..name
                .find(|c: char| c.is_whitespace() || matches!(c, '/' | '>'))
                .unwrap_or(name.len())];
            if is(INLINE, name) {
                line.push(match closes {
                    _ if is(VOID, name) => Token::Void(raw),
                    true => Token::Close(name, raw),
                    false => Token::Open(name, raw),
                });
                continue;
            }
            d.line(&std::mem::take(&mut line), pre > 0);
            d.fixed(raw);
            if name.eq_ignore_ascii_case("pre") {
                pre = if closes { pre.saturating_sub(1) } else { pre + 1 };
            }
            if !closes && is(RAW, name) {
                let end = rest
                    .match_indices("</")
                    .find(|(i, _)| {
                        rest.get(i + 2..i + 2 + name.len())
                            .is_some_and(|n| n.eq_ignore_ascii_case(name))
                    })
                    .map_or(rest.len(), |(i, _)| i);
                d.fixed(&rest[..end]);
                rest = &rest[end..];
            }
        }
        d.line(&line, pre > 0);
        d
    }

    /// Adds what there is between two tags that separate texts.
    fn line(&mut self, tokens: &[Token], pre: bool) {
        let words = |t: &Token| matches!(t, Token::Text(s) if has_words(s, true));
        let (Some(first), Some(last)) =
            (tokens.iter().position(words), tokens.iter().rposition(words))
        else {
            return tokens.iter().for_each(|t| self.fixed(t.raw()));
        };
        // The other end of each tag.
        let mut other: Vec<Option<usize>> = vec![None; tokens.len()];
        let mut open: Vec<(&str, usize)> = Vec::new();
        for (i, t) in tokens.iter().enumerate() {
            match t {
                Token::Open(name, _) => open.push((name, i)),
                Token::Close(name, _) => {
                    let near = open.len().saturating_sub(MAX_OPEN);
                    let found =
                        open[near..].iter().rposition(|(n, _)| n.eq_ignore_ascii_case(name));
                    if let Some(p) = found {
                        let start = open[near + p].1;
                        open.truncate(near + p);
                        (other[start], other[i]) = (Some(i), Some(start));
                    }
                }
                _ => {}
            }
        }
        // From the first word to the last one, without leaving half of a tag out.
        let (mut lo, mut hi) = (first, last);
        let (mut seen_lo, mut seen_hi) = (first, first);
        let mut broken = false;
        while seen_lo > lo || seen_hi <= hi {
            let i = if seen_hi <= hi {
                seen_hi += 1;
                seen_hi - 1
            } else {
                seen_lo -= 1;
                seen_lo
            };
            match (tokens[i], other[i]) {
                (Token::Open(..) | Token::Close(..), None) => broken = true,
                (_, Some(o)) => (lo, hi) = (lo.min(o), hi.max(o)),
                _ => {}
            }
        }
        if broken {
            for t in tokens {
                match t {
                    Token::Text(s) if has_words(s, true) => {
                        self.segment(std::slice::from_ref(t), &[None], 0, pre)
                    }
                    _ => self.fixed(t.raw()),
                }
            }
            return;
        }
        tokens[..lo].iter().for_each(|t| self.fixed(t.raw()));
        self.segment(&tokens[lo..=hi], &other[lo..=hi], lo, pre);
        tokens[hi + 1..].iter().for_each(|t| self.fixed(t.raw()));
    }

    /// `other` has positions counted from `offset` before these tokens.
    fn segment(&mut self, tokens: &[Token], other: &[Option<usize>], offset: usize, pre: bool) {
        let mut source = String::new();
        let mut tags: Vec<(String, Option<String>)> = Vec::new();
        let mut number = vec![0; tokens.len()];
        for (i, t) in tokens.iter().enumerate() {
            match t {
                Token::Text(s) if pre => source.push_str(s),
                Token::Text(s) => {
                    for c in s.chars() {
                        match c {
                            // Not the non-breaking space.
                            ' ' | '\n' | '\r' | '\t' if source.ends_with(' ') => {}
                            ' ' | '\n' | '\r' | '\t' => source.push(' '),
                            // A loose one, that cannot be taken for a mark.
                            '<' => source.push_str("&lt;"),
                            c => source.push(c),
                        }
                    }
                }
                Token::Open(_, raw) => {
                    tags.push((raw.to_string(), Some(String::new())));
                    number[i] = tags.len();
                    source.push_str(&format!("<t{}>", tags.len()));
                }
                Token::Close(_, raw) => {
                    let n = number[other[i].unwrap_or(offset) - offset];
                    if let Some(tag) = n.checked_sub(1).and_then(|n| tags.get_mut(n)) {
                        tag.1 = Some(raw.to_string());
                    }
                    source.push_str(&format!("</t{n}>"));
                }
                Token::Void(raw) => {
                    tags.push((raw.to_string(), None));
                    source.push_str(&format!("<t{}/>", tags.len()));
                }
            }
        }
        let (before, text, after) = split_blanks(&source);
        self.fixed(before);
        self.parts.push(Part::Text(Segment { source: text.into(), tags: Some(tags) }));
        self.fixed(after);
    }

    /// The texts to translate, in order.
    pub fn texts(&self) -> Vec<&str> {
        self.parts
            .iter()
            .filter_map(|p| match p {
                Part::Text(s) => Some(s.source.as_str()),
                Part::Fixed(_) => None,
            })
            .collect()
    }

    /// The document with `translations` instead of [`texts`](Self::texts). Those that are missing
    /// stay in the original language.
    pub fn fill(&self, translations: &[String]) -> String {
        let mut next = translations.iter();
        let mut out = String::new();
        for p in &self.parts {
            match p {
                Part::Fixed(s) => out.push_str(s),
                Part::Text(s) => {
                    let text = next.next().unwrap_or(&s.source);
                    match &s.tags {
                        None => out.push_str(text),
                        Some(tags) => out.push_str(&with_tags(text, tags)),
                    }
                }
            }
        }
        out
    }
}

enum Mark {
    Open(usize),
    Close(usize),
    Void(usize),
}

/// The mark at the start of `s` and its length.
fn mark(s: &str) -> Option<(Mark, usize)> {
    let inside = &s[1..s.bytes().take(16).position(|b| b == b'>')?];
    let len = inside.len() + 2;
    let number = |s: &str| s.strip_prefix('t')?.parse::<usize>().ok()?.checked_sub(1);
    if let Some(n) = inside.strip_prefix('/').and_then(number) {
        return Some((Mark::Close(n), len));
    }
    if let Some(n) = inside.strip_suffix('/').and_then(|s| number(s.trim_end())) {
        return Some((Mark::Void(n), len));
    }
    Some((Mark::Open(number(inside)?), len))
}

/// Text of a translation with the original tags. If the marks do not match them, only the text.
fn with_tags(text: &str, tags: &[(String, Option<String>)]) -> String {
    let (mut out, mut bare) = (String::new(), String::new());
    let mut open = Vec::new();
    let mut used = vec![false; tags.len()];
    let mut good = true;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '<'
            && let Some((m, len)) = mark(rest)
        {
            rest = &rest[len..];
            match m {
                Mark::Close(n) if open.last() == Some(&n) => {
                    open.pop();
                    out.push_str(tags[n].1.as_deref().unwrap_or_default());
                }
                Mark::Open(n) | Mark::Void(n)
                    if tags.get(n).is_some_and(|t| t.1.is_some() == matches!(m, Mark::Open(_)))
                        && !used[n] =>
                {
                    used[n] = true;
                    out.push_str(&tags[n].0);
                    if matches!(m, Mark::Open(_)) {
                        open.push(n);
                    }
                }
                _ => good = false,
            }
            continue;
        }
        let len = match c {
            '&' => entity(rest).unwrap_or(1),
            c => c.len_utf8(),
        };
        let shown = match &rest[..len] {
            "&" => "&amp;",
            "<" => "&lt;",
            ">" => "&gt;",
            s => s,
        };
        out.push_str(shown);
        bare.push_str(shown);
        rest = &rest[len..];
    }
    if good && open.is_empty() && used.iter().all(|u| *u) { out } else { bare }
}

/// Beginning of a message, to find out its language: without the quoted lines, unless there is
/// nothing else. `None` if there is too little text to tell.
pub fn excerpt(subject: &str, body: &Document, max: usize) -> Option<String> {
    let mut own = String::from(subject.trim());
    let mut quoted = String::new();
    for text in body.texts() {
        for line in text.lines() {
            let out = if line.trim_start().starts_with('>') { &mut quoted } else { &mut own };
            if out.len() < max * 4 {
                out.push('\n');
                out.push_str(&without_marks(line));
            }
        }
    }
    let letters = |s: &str| s.chars().filter(|c| c.is_alphabetic()).count();
    let text = if letters(&own) >= 20 { own } else { own + &quoted };
    let text: String = text.trim().chars().take(max).collect();
    (letters(&text) >= 10).then_some(text)
}

fn without_marks(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        match mark(&rest[i..]) {
            Some((_, len)) => rest = &rest[i + len..],
            None => {
                out.push('<');
                rest = &rest[i + 1..];
            }
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(html: &str) {
        let d = Document::html(html);
        let texts: Vec<String> = d.texts().iter().map(|t| t.to_string()).collect();
        assert_eq!(d.fill(&texts), html);
    }

    #[test]
    fn the_original_comes_back() {
        for html in [
            "",
            "hola",
            "<p>Hola, <b>Ana</b></p>",
            "<p><b>Hola</b> a <a href='x>y'>todos <i>aquí</i></a>.</p> ",
            "<html><head><style>p > b{}</style><title>x</title></head><body>a<br>b</body></html>",
            "<b>uno<br>dos</b> tres</i>",
            "a <!-- no <b> --> b",
            "x &amp; y &eacute; &lt;z&gt;",
            "<pre>a\n   b</pre>",
            "<p>uno <img src=x> dos</p",
            "<table><tr><td> 1 </td><td>uno</td></tr></table>",
            "<P>UNO <B>DOS</b></P>",
        ] {
            same(html);
        }
    }

    #[test]
    fn texts_of_html() {
        let texts = |h: &str| Document::html(h).texts().join("|");
        assert_eq!(texts("<div><b>Hola</b></div>"), "Hola");
        assert_eq!(texts("<p>Hola <b>Ana</b>, qué\n  tal</p>"), "Hola <t1>Ana</t1>, qué tal");
        assert_eq!(texts("<p><b>A</b> y <img src=x>c</p>"), "<t1>A</t1> y <t2/>c");
        assert_eq!(texts("uno<br>dos<script>no</script><style>no</style>"), "uno|dos");
        assert_eq!(texts("<td>&nbsp;&zwnj;</td><td>12 €</td><td>https://a.es/b</td>"), "");
        assert_eq!(texts("<b>uno <i>dos</b> tres"), "uno|dos|tres");
        assert_eq!(texts("3 < 4 seguro"), "3 &lt; 4 seguro");
    }

    #[test]
    fn translation_keeps_the_tags() {
        let d = Document::html("<p>Red <a href=\"u\">house</a> <img src=i>here</p>");
        assert_eq!(d.texts(), ["Red <t1>house</t1> <t2/>here"]);
        let fill = |t: &str| d.fill(&[t.to_string()]);
        assert_eq!(
            fill("<t2/>La <t1>casa</t1> roja"),
            "<p><img src=i>La <a href=\"u\">casa</a> roja</p>"
        );
        // Marks that do not match: only the text.
        for bad in ["La <t1>casa roja<t2/>", "La casa roja", "<t2/><t1></t1><t1>La casa roja</t1>"]
        {
            assert_eq!(fill(bad), "<p>La casa roja</p>", "{bad}");
        }
    }

    #[test]
    fn translation_cannot_add_html() {
        let d = Document::html("<p>Hello</p>");
        let out = d.fill(&["<a href=\"https://evil.example\">x</a> & y &amp; <t9>".into()]);
        assert_eq!(out, "<p>&lt;a href=\"https://evil.example\"&gt;x&lt;/a&gt; &amp; y &amp; </p>");
    }

    #[test]
    fn plain_text_by_paragraphs() {
        let text = "Hello,\n\nfirst\nsecond\n \n-----\n1 < 2 & yes\n";
        let d = Document::plain(text);
        assert_eq!(d.texts(), ["Hello,", "first\nsecond", "-----\n1 < 2 & yes"]);
        assert_eq!(d.fill(&[]), text);
        let new = ["Hola:".into(), "uno".into(), "<b>".into()];
        assert_eq!(d.fill(&new), "Hola:\n\nuno\n \n<b>\n");
    }

    #[test]
    fn excerpt_without_quotes() {
        let d = Document::plain("Guten Tag, wie geht es dir heute?\n\n> Hola, ¿qué tal?\n");
        assert_eq!(excerpt("AW: x", &d, 100).unwrap(), "AW: x\nGuten Tag, wie geht es dir heute?");
        let d = Document::plain("ok\n\n> Hola, ¿qué tal estás?\n");
        assert_eq!(excerpt("", &d, 100).unwrap(), "ok\n> Hola, ¿qué tal estás?");
        assert_eq!(excerpt("", &Document::plain("ok"), 100), None);
        let d = Document::html("<p>Guten <b>Tag</b>, liebe Freunde</p>");
        assert_eq!(excerpt("", &d, 9).as_deref(), None);
        assert_eq!(excerpt("", &d, 50).unwrap(), "Guten Tag, liebe Freunde");
    }

    #[test]
    fn broken_html_does_not_take_long() {
        let start = std::time::Instant::now();
        for piece in ["<b>a", "<a", "<b><i>x</b>", "</b>a", "<!--", "a<", "<style>x", "<pre>\n"] {
            same(&piece.repeat(50_000));
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(20));
    }
}
