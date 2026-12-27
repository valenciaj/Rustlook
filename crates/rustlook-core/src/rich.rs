// SPDX-License-Identifier: GPL-3.0-or-later
//! Text with simple formatting: what the composer writes, its HTML and its plain text version.

/// Bold, italic, link… of a piece of text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    Text {
        text: String,
        style: Style,
    },
    /// Embedded image: its content is the attachment with this Content-ID (without `<>`).
    Image {
        content_id: String,
        name: String,
        width: Option<u32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Bullet,
    Numbered,
}

impl ListKind {
    /// What is written before item number `n`.
    pub fn marker(self, n: usize) -> String {
        match self {
            Self::Bullet => "• ".into(),
            Self::Numbered => format!("{n}. "),
        }
    }
}

/// One line. Quoted lines start with `>`, as in plain text mail.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Paragraph {
    pub list: Option<ListKind>,
    pub spans: Vec<Span>,
}

impl Paragraph {
    /// Adds text, joined to the previous piece if the style is the same.
    pub fn push_text(&mut self, new: &str, new_style: &Style) {
        if new.is_empty() {
            return;
        }
        if let Some(Span::Text { text, style }) = self.spans.last_mut()
            && style == new_style
        {
            text.push_str(new);
            return;
        }
        self.spans.push(Span::Text { text: new.into(), style: new_style.clone() });
    }

    /// Quote level and the line without its `>` marks.
    fn unquoted(&self) -> (usize, Paragraph) {
        let mut out = self.clone();
        let mut level = 0;
        if self.list.is_none()
            && let Some(Span::Text { text, .. }) = out.spans.first_mut()
        {
            let mut rest = text.as_str();
            while let Some(r) = rest.strip_prefix('>') {
                level += 1;
                rest = r.strip_prefix(' ').unwrap_or(r);
            }
            *text = rest.to_string();
        }
        (level, out)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RichText {
    pub paragraphs: Vec<Paragraph>,
}

impl RichText {
    pub fn from_plain(text: &str) -> Self {
        let line = |l: &str| {
            let mut p = Paragraph::default();
            p.push_text(l, &Style::default());
            p
        };
        Self { paragraphs: text.split('\n').map(line).collect() }
    }

    /// Does it have anything that plain text cannot show?
    pub fn is_formatted(&self) -> bool {
        self.paragraphs.iter().any(|p| {
            p.list.is_some()
                || p.spans.iter().any(|s| match s {
                    Span::Text { style, .. } => *style != Style::default(),
                    Span::Image { .. } => true,
                })
        })
    }

    /// Is there anything written, apart from spaces?
    pub fn has_text(&self) -> bool {
        let written = |s: &Span| matches!(s, Span::Text { text, .. } if !text.trim().is_empty());
        self.paragraphs.iter().any(|p| p.spans.iter().any(written))
    }

    pub fn to_plain(&self) -> String {
        let mut lines = Vec::new();
        let mut number = 0;
        for p in &self.paragraphs {
            number = if p.list == Some(ListKind::Numbered) { number + 1 } else { 0 };
            let mut line = p.list.map(|k| k.marker(number)).unwrap_or_default();
            for (i, s) in p.spans.iter().enumerate() {
                match s {
                    Span::Image { name, .. } => line.push_str(&format!("[{name}]")),
                    Span::Text { text, style } => {
                        line.push_str(text);
                        // The address goes once, after the whole link.
                        let Some(url) = &style.link else { continue };
                        let goes_on = matches!(p.spans.get(i + 1),
                            Some(Span::Text { style, .. }) if style.link.as_ref() == Some(url));
                        let shown = |u: &str| line.ends_with(u);
                        if !goes_on && !shown(url) && !shown(url.trim_start_matches("mailto:")) {
                            line.push_str(&format!(" ({url})"));
                        }
                    }
                }
            }
            lines.push(line);
        }
        lines.join("\n")
    }

    pub fn to_html(&self) -> String {
        let mut out = String::from("<html><body>\n");
        let mut level = 0;
        let mut list = None;
        for p in &self.paragraphs {
            let (quote, p) = p.unquoted();
            if list != p.list || level != quote {
                close_list(&mut out, list);
                while level > quote {
                    out.push_str("</blockquote>\n");
                    level -= 1;
                }
                while level < quote {
                    out.push_str(
                        "<blockquote type=\"cite\" style=\"margin:0 0 0 .8ex;\
                         border-left:1px solid #ccc;padding-left:1ex\">\n",
                    );
                    level += 1;
                }
                out.push_str(match p.list {
                    Some(ListKind::Bullet) => "<ul>\n",
                    Some(ListKind::Numbered) => "<ol>\n",
                    None => "",
                });
                list = p.list;
            }
            let tag = if list.is_some() { "li" } else { "div" };
            out.push_str(&format!("<{tag}>{}</{tag}>\n", line_html(&p.spans)));
        }
        close_list(&mut out, list);
        out.push_str(&"</blockquote>\n".repeat(level));
        out.push_str("</body></html>\n");
        out
    }

    /// Reads HTML keeping what the composer can show; the rest is left as text.
    pub fn from_html(html: &str) -> Self {
        let mut r = Reader::default();
        r.read(html);
        r.finish()
    }
}

fn close_list(out: &mut String, list: Option<ListKind>) {
    out.push_str(match list {
        Some(ListKind::Bullet) => "</ul>\n",
        Some(ListKind::Numbered) => "</ol>\n",
        None => "",
    });
}

pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn line_html(spans: &[Span]) -> String {
    let mut out = String::new();
    // HTML drops the spaces at the ends of a line and joins those in a row.
    let mut after_space = true;
    for (i, span) in spans.iter().enumerate() {
        let (text, style) = match span {
            Span::Image { content_id, name, width } => {
                let width = width.map(|w| format!(" width=\"{w}\"")).unwrap_or_default();
                out.push_str(&format!(
                    "<img src=\"cid:{}\" alt=\"{}\"{width} style=\"max-width:100%;height:auto\">",
                    escape(content_id),
                    escape(name)
                ));
                after_space = false;
                continue;
            }
            Span::Text { text, style } => (text, style),
        };
        let mut spaced = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let last = chars.peek().is_none() && i + 1 == spans.len();
            match c {
                '\t' => spaced.push_str("\u{a0}\u{a0}\u{a0}\u{a0}"),
                ' ' if after_space || last => spaced.push('\u{a0}'),
                c => spaced.push(c),
            }
            after_space = c == ' ' || c == '\t';
        }
        let tags = [(style.bold, "b"), (style.italic, "i"), (style.underline, "u")];
        let tags = tags.into_iter().chain([(style.strike, "s")]);
        let tags: Vec<&str> = tags.filter(|t| t.0).map(|t| t.1).collect();
        for t in &tags {
            out.push_str(&format!("<{t}>"));
        }
        match &style.link {
            Some(url) => {
                out.push_str(&format!("<a href=\"{}\">{}</a>", escape(url), escape(&spaced)))
            }
            None => out.push_str(&with_links(&spaced)),
        }
        for t in tags.iter().rev() {
            out.push_str(&format!("</{t}>"));
        }
    }
    if out.is_empty() { "<br>".into() } else { out.replace('\u{a0}', "&nbsp;") }
}

/// Escapes text and makes links of the web addresses in it.
fn with_links(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = ["https://", "http://"].iter().filter_map(|p| rest.find(p)).min() {
        let (before, from) = rest.split_at(start);
        let end = from
            .find(|c: char| c.is_whitespace() || c.is_control() || "<>\"".contains(c))
            .unwrap_or(from.len());
        let url = from[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'']);
        out.push_str(&escape(before));
        if url.ends_with("//") || url.ends_with("http") || url.ends_with("https") {
            out.push_str(&escape(&from[..end]));
            rest = &from[end..];
            continue;
        }
        out.push_str(&format!("<a href=\"{0}\">{0}</a>", escape(url)));
        rest = &from[url.len()..];
    }
    out + &escape(rest)
}

/// Completes and checks an address typed by the user: `example.com` and `ana@example.com` are
/// also accepted. `None` if it cannot be a link.
pub fn normalize_url(input: &str) -> Option<String> {
    let url = input.trim();
    if url.is_empty() || url.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let lower = url.to_ascii_lowercase();
    for scheme in ["https://", "http://", "mailto:", "tel:"] {
        if let Some(rest) = lower.strip_prefix(scheme) {
            return (!rest.is_empty()).then(|| url.to_string());
        }
    }
    let host = url.split(['/', '?', '#']).next().unwrap_or_default();
    // `javascript:…`, `file:…`; a port (`example.com:8080`) is fine.
    if let Some((_, port)) = host.split_once(':')
        && (port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    if !host.contains('.') || host.starts_with('.') || host.ends_with('.') {
        return None;
    }
    Some(if host.contains('@') { format!("mailto:{url}") } else { format!("https://{url}") })
}

/// Reads HTML into lines.
#[derive(Default)]
struct Reader {
    done: Vec<Paragraph>,
    line: Paragraph,
    /// The current line exists even if it is empty.
    open: bool,
    quote: usize,
    lists: Vec<ListKind>,
    /// Open `<li>` whose marker has not been used yet.
    item: Option<ListKind>,
    bold: usize,
    italic: usize,
    underline: usize,
    strike: usize,
    links: Vec<Option<String>>,
    pre: usize,
}

impl Reader {
    fn read(&mut self, html: &str) {
        let mut rest = html;
        while let Some(i) = rest.find('<') {
            self.text(&rest[..i]);
            rest = &rest[i..];
            if let Some(r) = rest.strip_prefix("<!--") {
                rest = r.find("-->").map_or("", |e| &r[e + 3..]);
                continue;
            }
            if !rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c)) {
                self.text("<");
                rest = &rest[1..];
                continue;
            }
            let Some(end) = tag_end(rest) else { return };
            let tag = &rest[1..end];
            rest = &rest[end + 1..];
            let (closing, tag) = match tag.strip_prefix('/') {
                Some(t) => (true, t),
                None => (false, tag),
            };
            let len = tag.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(tag.len());
            let name = tag[..len].to_ascii_lowercase();
            if !closing && matches!(name.as_str(), "style" | "script" | "title" | "head") {
                let close = format!("</{name}");
                rest = find_ignore_case(rest, &close).map_or("", |i| &rest[i..]);
                continue;
            }
            self.tag(&name, closing, &tag[len..]);
        }
        self.text(rest);
    }

    fn tag(&mut self, name: &str, closing: bool, attrs: &str) {
        let count = |n: &mut usize| *n = if closing { n.saturating_sub(1) } else { *n + 1 };
        match name {
            "b" | "strong" => count(&mut self.bold),
            "i" | "em" => count(&mut self.italic),
            "u" | "ins" => count(&mut self.underline),
            "s" | "strike" | "del" => count(&mut self.strike),
            "a" if closing => {
                self.links.pop();
            }
            "a" => self.links.push(attr(attrs, "href").and_then(|u| {
                let u = u.trim().to_string();
                normalize_url(&u).filter(|n| *n == u)
            })),
            "br" if !closing => {
                self.open = true;
                self.end_line();
            }
            "img" if !closing => {
                let name = attr(attrs, "alt").filter(|a| !a.is_empty());
                match attr(attrs, "src").as_deref().and_then(|s| s.strip_prefix("cid:")) {
                    Some(cid) => {
                        self.start_line();
                        self.line.spans.push(Span::Image {
                            content_id: cid.to_string(),
                            name: name.unwrap_or_else(|| "image".into()),
                            width: attr(attrs, "width").and_then(|w| w.parse().ok()),
                        });
                    }
                    None => self.text(&name.map(|n| escape(&n)).unwrap_or_default()),
                }
            }
            "ul" | "ol" => {
                self.end_line();
                self.item = None;
                if closing {
                    self.lists.pop();
                } else {
                    let ordered = name == "ol";
                    self.lists.push(if ordered { ListKind::Numbered } else { ListKind::Bullet });
                }
            }
            "li" => {
                if closing && self.item.is_some() {
                    self.start_line();
                }
                self.end_line();
                let kind = self.lists.last().copied().unwrap_or(ListKind::Bullet);
                self.item = (!closing).then_some(kind);
            }
            "blockquote" => {
                self.end_line();
                count(&mut self.quote);
            }
            "pre" => {
                self.end_line();
                count(&mut self.pre);
            }
            // Paragraphs have a blank line after them.
            "p" => {
                self.end_line();
                if closing && self.lists.is_empty() {
                    self.open = true;
                    self.end_line();
                }
            }
            "td" | "th" if closing => self.text(" "),
            "div" | "tr" | "table" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "hr" | "body"
            | "section" | "article" | "header" | "footer" => self.end_line(),
            _ => {}
        }
    }

    fn start_line(&mut self) {
        self.open = true;
        if !self.line.spans.is_empty() || self.line.list.is_some() {
            return;
        }
        let item = self.item.take();
        if self.quote > 0 {
            // Quoted lines are plain: the marker is written as text.
            let marker = item.map(|k| match k {
                ListKind::Bullet => k.marker(1),
                ListKind::Numbered => "- ".into(),
            });
            let start = format!("{} {}", ">".repeat(self.quote), marker.unwrap_or_default());
            self.line.push_text(&start, &Style::default());
        } else {
            self.line.list = item;
        }
    }

    fn end_line(&mut self) {
        if !self.open {
            return;
        }
        self.start_line();
        let mut line = std::mem::take(&mut self.line);
        // The space left by the line breaks of the source; written ones are still U+00A0.
        if self.pre == 0
            && let Some(Span::Text { text, .. }) = line.spans.last_mut()
            && text.ends_with(' ')
            && !(self.quote > 0 && text.trim_start_matches('>') == " ")
        {
            text.pop();
        }
        for s in &mut line.spans {
            if let Span::Text { text, .. } = s {
                *text = text.replace('\u{a0}', " ");
            }
        }
        line.spans.retain(|s| !matches!(s, Span::Text { text, .. } if text.is_empty()));
        self.done.push(line);
        self.open = false;
    }

    fn text(&mut self, raw: &str) {
        let text = unescape(raw);
        let style = Style {
            bold: self.bold > 0,
            italic: self.italic > 0,
            underline: self.underline > 0,
            strike: self.strike > 0,
            link: self.links.last().cloned().flatten(),
        };
        if self.pre > 0 {
            for (i, l) in text.split('\n').enumerate() {
                if i > 0 {
                    self.open = true;
                    self.end_line();
                }
                if !l.is_empty() {
                    self.start_line();
                    self.line.push_text(l.trim_end_matches('\r'), &style);
                }
            }
            return;
        }
        let mut out = String::new();
        let mut after_space = match self.line.spans.last() {
            None => true,
            Some(Span::Text { text, .. }) => text.ends_with(' '),
            Some(Span::Image { .. }) => false,
        };
        for c in text.chars() {
            let space = matches!(c, ' ' | '\t' | '\n' | '\r');
            if !space {
                out.push(c);
            } else if !after_space {
                out.push(' ');
            }
            after_space = space;
        }
        if !out.is_empty() {
            self.start_line();
            self.line.push_text(&out, &style);
        }
    }

    fn finish(mut self) -> RichText {
        self.end_line();
        if self.done.is_empty() {
            self.done.push(Paragraph::default());
        }
        RichText { paragraphs: self.done }
    }
}

/// Where a tag that starts at the beginning of `s` ends, skipping any `>` between quotes.
pub(crate) fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), c) if q == c => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    s.find('>')
}

fn find_ignore_case(s: &str, wanted: &str) -> Option<usize> {
    s.as_bytes().windows(wanted.len()).position(|w| w.eq_ignore_ascii_case(wanted.as_bytes()))
}

/// Value of an attribute.
pub(crate) fn attr(attrs: &str, wanted: &str) -> Option<String> {
    let mut rest = attrs;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        let len = rest.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(rest.len());
        let (name, after) = rest.split_at(len);
        let Some(value) = after.trim_start().strip_prefix('=') else {
            rest = after;
            continue;
        };
        let value = value.trim_start();
        let (value, after) = match value.chars().next() {
            Some(q @ ('"' | '\'')) => {
                let v = &value[1..];
                let end = v.find(q).unwrap_or(v.len());
                (&v[..end], v.get(end + 1..).unwrap_or(""))
            }
            _ => value.split_at(value.find(char::is_whitespace).unwrap_or(value.len())),
        };
        if name.eq_ignore_ascii_case(wanted) {
            return Some(unescape(value));
        }
        rest = after;
    }
}

/// Undoes the HTML entities: numbers and the names seen in mail.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        match end.and_then(|e| Some((e, entity(&rest[1..e])?))) {
            Some((e, c)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn entity(name: &str) -> Option<char> {
    if let Some(n) = name.strip_prefix('#') {
        let code = match n.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => n.parse().ok()?,
        };
        return char::from_u32(code);
    }
    const NAMES: &[(&str, char)] = &[
        ("amp", '&'),
        ("lt", '<'),
        ("gt", '>'),
        ("quot", '"'),
        ("apos", '\''),
        ("nbsp", '\u{a0}'),
        ("aacute", 'á'),
        ("eacute", 'é'),
        ("iacute", 'í'),
        ("oacute", 'ó'),
        ("uacute", 'ú'),
        ("Aacute", 'Á'),
        ("Eacute", 'É'),
        ("Iacute", 'Í'),
        ("Oacute", 'Ó'),
        ("Uacute", 'Ú'),
        ("ntilde", 'ñ'),
        ("Ntilde", 'Ñ'),
        ("uuml", 'ü'),
        ("Uuml", 'Ü'),
        ("ccedil", 'ç'),
        ("Ccedil", 'Ç'),
        ("iquest", '¿'),
        ("iexcl", '¡'),
        ("laquo", '«'),
        ("raquo", '»'),
        ("ldquo", '“'),
        ("rdquo", '”'),
        ("lsquo", '‘'),
        ("rsquo", '’'),
        ("hellip", '…'),
        ("ndash", '–'),
        ("mdash", '—'),
        ("bull", '•'),
        ("middot", '·'),
        ("euro", '€'),
        ("copy", '©'),
        ("reg", '®'),
        ("ordm", 'º'),
        ("ordf", 'ª'),
        ("deg", '°'),
    ];
    NAMES.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str, style: Style) -> Span {
        Span::Text { text: t.into(), style }
    }

    fn sample() -> RichText {
        let bold = Style { bold: true, ..Default::default() };
        let link = Style {
            italic: true,
            link: Some("https://example.com/?a=1&b=\"2\"".into()),
            ..Default::default()
        };
        let mut r = RichText::from_plain("Hola  <Ana> & cía:\n");
        let p = |list, spans| Paragraph { list, spans };
        r.paragraphs.extend([
            p(Some(ListKind::Bullet), vec![text("uno ", bold.clone()), text("dos", link)]),
            p(Some(ListKind::Bullet), vec![]),
            p(Some(ListKind::Numbered), vec![text("primero", Style::default())]),
            p(Some(ListKind::Numbered), vec![text("segundo", bold)]),
            p(
                None,
                vec![
                    text("Foto ", Style::default()),
                    Span::Image {
                        content_id: "i1@example.com".into(),
                        name: "a \"b\".png".into(),
                        width: Some(300),
                    },
                ],
            ),
        ]);
        let tail = "\n  sangrado\n\n-- \nJavier\n\nAna escribió:\n> hola\n> \n> > antes\n> fin\n";
        r.paragraphs.extend(RichText::from_plain(tail).paragraphs);
        r
    }

    #[test]
    fn html_roundtrip() {
        let r = sample();
        let html = r.to_html();
        let mut back = RichText::from_html(&html);
        // Nested quotes are written without spaces between marks.
        for p in &mut back.paragraphs {
            if let Some(Span::Text { text, .. }) = p.spans.first_mut() {
                *text = text.replace(">> ", "> > ");
            }
        }
        assert_eq!(back, r, "{html}");
    }

    #[test]
    fn plain_version() {
        let plain = sample().to_plain();
        assert!(
            plain.contains(
                "\n• uno dos (https://example.com/?a=1&b=\"2\")\n• \n1. primero\n2. segundo\n\
                 Foto [a \"b\".png]\n"
            ),
            "{plain}"
        );
        let t = "Hola\n\n  a\t> b\n> c\n";
        assert_eq!(RichText::from_plain(t).to_plain(), t);
        assert!(!RichText::from_plain(t).is_formatted());
        assert!(sample().is_formatted());
    }

    #[test]
    fn addresses_become_links() {
        assert_eq!(
            with_links("ver https://a.es/x?a=1&b=2, y (http://b.es). <http://> fin"),
            "ver <a href=\"https://a.es/x?a=1&amp;b=2\">https://a.es/x?a=1&amp;b=2</a>, y \
             (<a href=\"http://b.es\">http://b.es</a>). &lt;http://&gt; fin"
        );
    }

    #[test]
    fn html_of_other_programs() {
        let r = RichText::from_html(
            "<!DOCTYPE html><html><head><style>p{color:red}</style></head><body>\n\
             <!-- x > y --><p>Hola <strong>equipo</strong>,<br>\n  ma&ntilde;ana &lt;3 &bogus; 1 < 2</p>\n\
             <ol>\n<li>uno</li>\n<li><p>dos</p></li></ol>\
             <a href=\"javascript:alert(1)\" title='>'>no</a>\
             <pre>a  b\nc</pre><script>alert('<b>')</script>\
             <img src=\"https://x/t.gif\" alt=\"logo\"></body></html>",
        );
        assert_eq!(
            r.to_plain(),
            "Hola equipo,\nmañana <3 &bogus; 1 < 2\n\n1. uno\n2. dos\nno\na  b\nc\nlogo"
        );
        assert!(!r.to_html().contains("javascript"));
        // Broken HTML must not panic.
        for s in ["", "<", "<b", "</", "&", "<a href='ñ", "<!--", "&#xFFFFFFFF;ñ;", "<img src=ñ>"]
        {
            RichText::from_html(s);
        }
    }

    #[test]
    fn typed_addresses() {
        let n = |s| normalize_url(s);
        assert_eq!(n(" example.com/a ").as_deref(), Some("https://example.com/a"));
        assert_eq!(n("example.com:8080").as_deref(), Some("https://example.com:8080"));
        assert_eq!(n("ana@example.com").as_deref(), Some("mailto:ana@example.com"));
        assert_eq!(n("HTTP://x").as_deref(), Some("HTTP://x"));
        for bad in ["", "hola", "https://", "a b.com", "javascript:alert(1.0)", "file:///etc/x.y"] {
            assert_eq!(n(bad), None, "{bad}");
        }
    }
}
