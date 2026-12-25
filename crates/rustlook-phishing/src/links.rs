// SPDX-License-Identifier: GPL-3.0-or-later
//! Links of a message: where they go and which site they claim to go to.

use crate::domains::is_plain_site;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts, states,
};
use std::cell::RefCell;
use url::Url;

/// Links looked at per message.
const MAX_LINKS: usize = 500;
/// Characters kept of the text of a link.
const MAX_LABEL: usize = 2000;

#[derive(Debug)]
pub struct Link {
    pub target: Url,
    /// Site named in the visible text, if it names one.
    pub shown: Option<String>,
}

#[derive(Debug, Default)]
pub struct Page {
    pub links: Vec<Link>,
    pub password_form: bool,
}

#[derive(Default)]
struct State {
    page: Page,
    base: Option<Url>,
    /// Open link: address and visible text so far.
    open: Option<(String, String)>,
}

impl State {
    fn close_link(&mut self) {
        let Some((href, label)) = self.open.take() else { return };
        if self.page.links.len() >= MAX_LINKS {
            return;
        }
        let url = Url::options().base_url(self.base.as_ref()).parse(href.trim());
        if let Some(target) = url.ok().and_then(web) {
            self.page.links.push(Link { target, shown: shown_site(&label) });
        }
    }
}

/// The same tokenizer as a browser, so that the message cannot be read here one way and shown
/// another.
#[derive(Default)]
struct Sink(RefCell<State>);

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut st = self.0.borrow_mut();
        match token {
            Token::CharacterTokens(t) => {
                if let Some((_, label)) = &mut st.open
                    && label.len() < MAX_LABEL
                {
                    label.push_str(&t);
                }
            }
            Token::TagToken(tag) => return tag_token(&mut st, &tag),
            Token::EOFToken => st.close_link(),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn tag_token(st: &mut State, tag: &Tag) -> TokenSinkResult<()> {
    let attr =
        |name: &str| tag.attrs.iter().find(|a| &*a.name.local == name).map(|a| a.value.to_string());
    let start = tag.kind == TagKind::StartTag;
    match &*tag.name {
        "a" => {
            st.close_link();
            if start {
                st.open = attr("href").map(|h| (h, String::new()));
            }
        }
        "base" if start && st.base.is_none() => {
            st.base = attr("href").and_then(|h| Url::parse(h.trim()).ok());
        }
        "input" if start => {
            let kind = attr("type").unwrap_or_default();
            st.page.password_form |= kind.trim().eq_ignore_ascii_case("password");
        }
        // Separate blocks are separate words.
        "br" | "p" | "div" | "td" | "tr" | "li" => {
            if let Some((_, label)) = &mut st.open {
                label.push(' ');
            }
        }
        // Their content is not markup.
        "style" | "script" | "xmp" | "iframe" | "noembed" | "noframes" if start => {
            return TokenSinkResult::RawData(states::RawKind::Rawtext);
        }
        "title" | "textarea" if start => {
            return TokenSinkResult::RawData(states::RawKind::Rcdata);
        }
        _ => {}
    }
    TokenSinkResult::Continue
}

pub fn from_html(html: &str) -> Page {
    let tokenizer = Tokenizer::new(Sink::default(), TokenizerOpts::default());
    let input = BufferQueue::default();
    input.push_back(html.into());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.0.take().page
}

/// Links written in a plain text message. They show where they go, so there is no label.
pub fn from_text(text: &str) -> Page {
    let links = text
        .split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"'))
        .filter_map(|w| w.find("http").map(|i| &w[i..]))
        .filter_map(|w| Url::parse(w.trim_end_matches([')', ',', '.', ';'])).ok())
        .filter_map(web)
        .take(MAX_LINKS)
        .map(|target| Link { target, shown: None })
        .collect();
    Page { links, password_form: false }
}

/// Keeps web links only and, if a mail provider wrapped them to check them, the original one.
fn web(url: Url) -> Option<Url> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?;
    let param = if host.ends_with(".safelinks.protection.outlook.com") {
        "url"
    } else if matches!(host, "www.google.com" | "google.com") && url.path() == "/url" {
        "q"
    } else {
        return Some(url);
    };
    let inner = url.query_pairs().find(|(k, _)| k == param).and_then(|(_, v)| Url::parse(&v).ok());
    Some(inner.filter(|u| matches!(u.scheme(), "http" | "https")).unwrap_or(url))
}

/// Security filters that rewrite every link without saying clearly where it went.
pub fn is_rewriter(host: &str) -> bool {
    [
        "urldefense.com",
        "urldefense.proofpoint.com",
        "protect.mimecast.com",
        "linkprotect.cudasvc.com",
    ]
    .iter()
    .any(|r| host == *r || host.strip_suffix(r).is_some_and(|h| h.ends_with(['.', '-'])))
}

/// Characters that are not seen: zero width, soft hyphen and text direction.
pub fn is_invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// Site that the text of a link says it goes to: an address anywhere in it, or a domain if it is
/// the whole text.
fn shown_site(label: &str) -> Option<String> {
    let label: String = label.chars().filter(|c| !is_invisible(*c)).collect();
    let label = label.trim().to_lowercase();
    let host = |w: &str| {
        let w = w.trim_matches(|c: char| matches!(c, '(' | ')' | '<' | '>' | '"' | ',' | '.'));
        let full = w.starts_with("http://") || w.starts_with("https://");
        if !full && !w.starts_with("www.") {
            return None;
        }
        let url = if full { Url::parse(w) } else { Url::parse(&format!("http://{w}")) }.ok()?;
        url.host_str().map(str::to_string)
    };
    label.split_whitespace().find_map(host).or_else(|| {
        let site = label.split(['/', '?', ':']).next()?;
        (!label.contains(char::is_whitespace) && is_plain_site(site)).then(|| site.to_string())
    })
}
