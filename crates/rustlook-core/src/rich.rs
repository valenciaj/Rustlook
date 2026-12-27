// SPDX-License-Identifier: GPL-3.0-or-later
//! Text with formatting: what the composer writes, its HTML and its plain text version.

/// Size of a piece of text, relative to the normal one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Size {
    Small,
    #[default]
    Normal,
    Large,
    Huge,
}

impl Size {
    pub const ALL: [Self; 4] = [Self::Small, Self::Normal, Self::Large, Self::Huge];

    /// Its value in the CSS `font-size` property.
    pub fn css(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Normal => "medium",
            Self::Large => "x-large",
            Self::Huge => "xx-large",
        }
    }

    /// How many times bigger than the normal text it is shown.
    pub fn scale(self) -> f64 {
        match self {
            Self::Small => 0.8,
            Self::Normal => 1.0,
            Self::Large => 1.5,
            Self::Huge => 2.0,
        }
    }
}

/// Bold, italic, link… of a piece of text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub mono: bool,
    pub size: Size,
    /// Colour of the letters, as `#rrggbb`.
    pub color: Option<String>,
    /// Colour behind the letters, as `#rrggbb`.
    pub highlight: Option<String>,
    pub link: Option<String>,
}

impl Style {
    /// What does not have its own HTML tag.
    fn css(&self) -> String {
        let mut css = Vec::new();
        if let Some(c) = self.color.as_deref().and_then(parse_color) {
            css.push(format!("color:{c}"));
        }
        if let Some(c) = self.highlight.as_deref().and_then(parse_color) {
            css.push(format!("background-color:{c}"));
        }
        if self.size != Size::Normal {
            css.push(format!("font-size:{}", self.size.css()));
        }
        css.join(";")
    }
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

impl Align {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    fn css(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }
}

/// Formatting of a whole line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineStyle {
    pub align: Align,
    /// 1 to 3, or 0 for normal text.
    pub heading: u8,
    /// Quote made by the user. Those of the message being answered are lines that start with `>`.
    pub quote: bool,
}

/// What a paragraph is, besides text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Block {
    /// The text in the spans.
    #[default]
    Text,
    /// Horizontal line.
    Rule,
    Table(Table),
}

/// Its cells do not contain other tables or horizontal lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    /// All the rows have the same number of cells.
    pub rows: Vec<Vec<Cell>>,
    /// The first row has the titles of the columns.
    pub header: bool,
}

pub type Cell = Vec<Paragraph>;

impl Table {
    pub fn new(rows: usize, columns: usize) -> Self {
        Self { rows: vec![vec![vec![Paragraph::default()]; columns]; rows], header: false }
    }

    pub fn columns(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }

    /// Completes the short rows and the empty cells.
    fn squared(mut self) -> Self {
        let columns = self.columns();
        for row in &mut self.rows {
            row.resize(columns, Cell::new());
            for cell in row.iter_mut().filter(|c| c.is_empty()) {
                cell.push(Paragraph::default());
            }
        }
        self
    }

    fn to_plain(&self) -> String {
        let text = |c: &Cell| {
            let text = RichText { paragraphs: c.clone() }.to_plain();
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let rows: Vec<Vec<String>> =
            self.rows.iter().map(|r| r.iter().map(text).collect()).collect();
        let width = |c: usize| {
            rows.iter().filter_map(|r| r.get(c)).map(|t| t.chars().count()).max().unwrap_or(0)
        };
        let widths: Vec<usize> = (0..self.columns()).map(width).collect();
        let mut lines = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let cells: Vec<String> =
                row.iter().zip(&widths).map(|(t, w)| format!("{t:<w$}", w = *w)).collect();
            lines.push(format!("| {} |", cells.join(" | ")));
            if i == 0 && self.header {
                let line: Vec<String> = widths.iter().map(|w| "-".repeat(*w)).collect();
                lines.push(format!("|-{}-|", line.join("-|-")));
            }
        }
        lines.join("\n")
    }

    fn to_html(&self) -> String {
        let mut out = String::from("<table style=\"border-collapse:collapse;margin:8px 0\">\n");
        for (i, row) in self.rows.iter().enumerate() {
            out.push_str("<tr>\n");
            for cell in row {
                let (tag, extra) = if i == 0 && self.header {
                    ("th", "background-color:#f0f0f0;color:#1e1e1e;text-align:left;")
                } else {
                    ("td", "")
                };
                out.push_str(&format!(
                    "<{tag} style=\"{extra}border:1px solid #c0c0c0;padding:4px 8px;\
                     vertical-align:top\">\n{}</{tag}>\n",
                    body_html(cell)
                ));
            }
            out.push_str("</tr>\n");
        }
        out + "</table>\n"
    }
}

/// One line. Quoted lines start with `>`, as in plain text mail.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Paragraph {
    pub list: Option<ListKind>,
    pub line: LineStyle,
    pub spans: Vec<Span>,
    pub block: Block,
}

impl Paragraph {
    pub fn of_block(block: Block) -> Self {
        Self { block, ..Default::default() }
    }

    fn is_formatted(&self) -> bool {
        self.list.is_some()
            || self.line != LineStyle::default()
            || self.block != Block::Text
            || self.spans.iter().any(|s| match s {
                Span::Text { style, .. } => *style != Style::default(),
                Span::Image { .. } => true,
            })
    }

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
            && !self.line.quote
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
        self.paragraphs.iter().any(Paragraph::is_formatted)
    }

    /// Is there anything written, apart from spaces?
    pub fn has_text(&self) -> bool {
        let written = |s: &Span| matches!(s, Span::Text { text, .. } if !text.trim().is_empty());
        fn any(paragraphs: &[Paragraph], written: &impl Fn(&Span) -> bool) -> bool {
            paragraphs.iter().any(|p| match &p.block {
                Block::Table(t) => t.rows.iter().flatten().any(|c| any(c, written)),
                _ => p.spans.iter().any(written),
            })
        }
        any(&self.paragraphs, &written)
    }

    pub fn to_plain(&self) -> String {
        let mut lines = Vec::new();
        let mut number = 0;
        for p in &self.paragraphs {
            number = if p.list == Some(ListKind::Numbered) { number + 1 } else { 0 };
            let mut line = p.list.map(|k| k.marker(number)).unwrap_or_default();
            match &p.block {
                Block::Text => {}
                Block::Rule => line.push_str(&"-".repeat(40)),
                Block::Table(t) => line.push_str(&t.to_plain()),
            }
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
            if p.line.quote {
                line = format!("> {}", line.replace('\n', "\n> "));
            }
            lines.push(line);
        }
        lines.join("\n")
    }

    /// The same without anything that is not allowed inside a table: other tables and
    /// horizontal lines are left as text.
    pub fn for_cell(self) -> Self {
        let line = |p: Paragraph| match p.block {
            Block::Text => vec![p],
            _ => Self::from_plain(&Self { paragraphs: vec![p] }.to_plain()).paragraphs,
        };
        Self { paragraphs: self.paragraphs.into_iter().flat_map(line).collect() }
    }

    pub fn to_html(&self) -> String {
        format!("<html><body>\n{}</body></html>\n", body_html(&self.paragraphs))
    }

    /// Reads HTML keeping what the composer can show; the rest is left as text.
    pub fn from_html(html: &str) -> Self {
        let mut r = Reader::default();
        r.read(html);
        r.finish()
    }
}

/// Class of the quotes made by the user, to know them from those of the message being answered.
const QUOTE_CLASS: &str = "user-quote";

fn body_html(paragraphs: &[Paragraph]) -> String {
    let mut out = String::new();
    let mut level = 0;
    let mut quoted = false;
    let mut list = None;
    for p in paragraphs {
        let (quote, p) = p.unquoted();
        if list != p.list || level != quote || quoted != p.line.quote {
            close_list(&mut out, list);
            while level > quote {
                out.push_str("</blockquote>\n");
                level -= 1;
            }
            if quoted && !p.line.quote {
                out.push_str("</blockquote>\n");
            }
            if p.line.quote && !quoted {
                out.push_str(&format!(
                    "<blockquote class=\"{QUOTE_CLASS}\" style=\"margin:8px 0;padding:4px 12px;\
                     border-left:3px solid #9a9996\">\n"
                ));
            }
            quoted = p.line.quote;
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
        match &p.block {
            Block::Text => {}
            Block::Rule => {
                out.push_str("<hr style=\"border:0;border-top:1px solid #c0c0c0\">\n");
                continue;
            }
            Block::Table(t) => {
                out.push_str(&t.to_html());
                continue;
            }
        }
        let align = match p.line.align {
            Align::Left => String::new(),
            a => format!(" style=\"text-align:{}\"", a.css()),
        };
        let text = line_html(&p.spans);
        let heading = p.line.heading.min(3);
        out.push_str(&match (list.is_some(), heading) {
            (true, 0) => format!("<li{align}>{text}</li>\n"),
            (true, h) => format!("<li{align}><h{h} style=\"margin:0\">{text}</h{h}></li>\n"),
            (false, 0) => format!("<div{align}>{text}</div>\n"),
            (false, h) => {
                let align = align.replace("style=\"", "style=\"margin:0;");
                let style = if align.is_empty() { " style=\"margin:0\"" } else { &align };
                format!("<h{h}{style}>{text}</h{h}>\n")
            }
        });
    }
    close_list(&mut out, list);
    out.push_str(&"</blockquote>\n".repeat(level + usize::from(quoted)));
    out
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
        let tags = tags.chain([(style.mono, "code")]);
        let tags: Vec<&str> = tags.filter(|t| t.0).map(|t| t.1).collect();
        for t in &tags {
            out.push_str(&format!("<{t}>"));
        }
        let css = style.css();
        if !css.is_empty() {
            out.push_str(&format!("<span style=\"{css}\">"));
        }
        match &style.link {
            Some(url) => {
                out.push_str(&format!("<a href=\"{}\">{}</a>", escape(url), escape(&spaced)))
            }
            None => out.push_str(&with_links(&spaced)),
        }
        if !css.is_empty() {
            out.push_str("</span>");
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

/// Value of a property in a `style` attribute.
fn css_value(css: &str, wanted: &str) -> Option<String> {
    let value = |d: &str| {
        let (name, value) = d.split_once(':')?;
        let value = value.trim().trim_end_matches("!important").trim_end().to_ascii_lowercase();
        name.trim().eq_ignore_ascii_case(wanted).then_some(value)
    };
    // The last one wins.
    css.split(';').rev().find_map(value)
}

/// `#rrggbb` from the ways of writing a colour seen in mail. `None` if it is not one of them.
pub fn parse_color(value: &str) -> Option<String> {
    let v = value.trim().to_ascii_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            6 => Some(v),
            3 => Some(format!("#{}", hex.chars().flat_map(|c| [c, c]).collect::<String>())),
            _ => None,
        };
    }
    if let Some(rgb) = v.strip_prefix("rgb(").and_then(|r| r.strip_suffix(')')) {
        let parts = rgb.split(',').map(|n| n.trim().parse::<u8>().ok());
        return match parts.collect::<Option<Vec<_>>>()?.as_slice() {
            [r, g, b] => Some(format!("#{r:02x}{g:02x}{b:02x}")),
            _ => None,
        };
    }
    const NAMES: &[(&str, &str)] = &[
        ("black", "#000000"),
        ("white", "#ffffff"),
        ("gray", "#808080"),
        ("grey", "#808080"),
        ("red", "#ff0000"),
        ("green", "#008000"),
        ("blue", "#0000ff"),
        ("yellow", "#ffff00"),
        ("orange", "#ffa500"),
        ("purple", "#800080"),
    ];
    NAMES.iter().find(|(n, _)| *n == v).map(|(_, c)| (*c).to_string())
}

/// A table being read, and the lines before it.
#[derive(Default)]
struct OpenTable {
    before: Vec<Paragraph>,
    table: Table,
    in_cell: bool,
    /// Tables inside this one, which are left as text.
    inner: usize,
    lists: Vec<ListKind>,
    aligns: Vec<(String, Option<Align>)>,
    own_quote: usize,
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
    mono: usize,
    /// Colour and size of each open `<span>` or `<font>`.
    fonts: Vec<(Option<String>, Option<String>, Option<Size>)>,
    links: Vec<Option<String>>,
    pre: usize,
    /// Heading level of the open `<h1>`…
    heading: u8,
    /// Open tags that can align their text.
    aligns: Vec<(String, Option<Align>)>,
    /// Open `<blockquote>`s: is it one made by the user?
    quotes: Vec<bool>,
    own_quote: usize,
    table: Option<OpenTable>,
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
        if self.table_tag(name, closing, attrs) {
            return;
        }
        if matches!(name, "div" | "p" | "center" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
            // The text before it is another line, with the alignment it had.
            if !self.line.spans.is_empty() {
                self.end_line();
            }
            if !closing {
                let align = if name == "center" { Some(Align::Center) } else { align_of(attrs) };
                self.aligns.push((name.into(), align));
            }
        }
        match name {
            "code" | "tt" | "kbd" | "samp" => count(&mut self.mono),
            "span" | "font" if closing => {
                self.fonts.pop();
            }
            "span" | "font" => {
                let css = attr(attrs, "style").unwrap_or_default();
                let color = css_value(&css, "color").or_else(|| attr(attrs, "color"));
                let back = css_value(&css, "background-color")
                    .or_else(|| css_value(&css, "background"))
                    .and_then(|c| parse_color(&c));
                let size = css_value(&css, "font-size")
                    .and_then(|v| Size::ALL.into_iter().find(|s| s.css() == v));
                self.fonts.push((color.and_then(|c| parse_color(&c)), back, size));
            }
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
                let own = if closing {
                    self.quotes.pop().unwrap_or_default()
                } else {
                    let own = attr(attrs, "class")
                        .is_some_and(|c| c.split_whitespace().any(|c| c == QUOTE_CLASS));
                    self.quotes.push(own);
                    own
                };
                count(if own { &mut self.own_quote } else { &mut self.quote });
            }
            "hr" if !closing && self.quote == 0 && self.table.is_none() => {
                self.end_line();
                let mut p = Paragraph::of_block(Block::Rule);
                p.line.quote = self.own_quote > 0;
                self.done.push(p);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.end_line();
                let level = name.as_bytes()[1] - b'0';
                self.heading = if closing { 0 } else { level.min(3) };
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
            "div" | "tr" | "table" | "hr" | "body" | "section" | "article" | "header"
            | "footer" | "center" => self.end_line(),
            _ => {}
        }
        if closing && let Some(i) = self.aligns.iter().rposition(|(n, _)| n == name) {
            self.aligns.truncate(i);
        }
    }

    /// Attends the tags of a table. Those in the message being answered stay as text, because
    /// its lines start with `>`.
    fn table_tag(&mut self, name: &str, closing: bool, attrs: &str) -> bool {
        if name == "table" && !closing && self.table.is_none() && self.quote == 0 {
            self.end_line();
            self.table = Some(OpenTable {
                before: std::mem::take(&mut self.done),
                lists: std::mem::take(&mut self.lists),
                aligns: std::mem::take(&mut self.aligns),
                own_quote: std::mem::take(&mut self.own_quote),
                ..Default::default()
            });
            return true;
        }
        let Some(open) = &mut self.table else { return false };
        match name {
            "table" if !closing => {
                open.inner += 1;
                return false;
            }
            "table" if open.inner > 0 => {
                open.inner -= 1;
                return false;
            }
            _ if open.inner > 0 => return false,
            "table" => self.end_table(),
            "tr" | "td" | "th" => {
                self.end_cell();
                let Some(open) = &mut self.table else { return true };
                if name == "tr" {
                    if !closing {
                        open.table.rows.push(Vec::new());
                    }
                    return true;
                }
                if closing {
                    return true;
                }
                if open.table.rows.is_empty() {
                    open.table.rows.push(Vec::new());
                }
                if name == "th" && open.table.rows.len() == 1 {
                    open.table.header = true;
                }
                open.in_cell = true;
                self.heading = 0;
                self.item = None;
                self.aligns = vec![(name.into(), align_of(attrs))];
            }
            "tbody" | "thead" | "tfoot" => {}
            _ => return false,
        }
        true
    }

    fn end_cell(&mut self) {
        self.end_line();
        let Some(open) = &mut self.table else { return };
        self.lists.clear();
        self.aligns.clear();
        if open.in_cell {
            let cell = std::mem::take(&mut self.done);
            if let Some(row) = open.table.rows.last_mut() {
                row.push(cell);
            }
            open.in_cell = false;
        } else {
            // Text outside the cells, like the title: it goes before the table.
            open.before.append(&mut self.done);
        }
    }

    fn end_table(&mut self) {
        self.end_cell();
        let Some(open) = self.table.take() else { return };
        self.done = open.before;
        self.lists = open.lists;
        self.aligns = open.aligns;
        self.own_quote = open.own_quote;
        let mut table = open.table;
        table.rows.retain(|r| !r.is_empty());
        if !table.rows.is_empty() {
            let mut p = Paragraph::of_block(Block::Table(table.squared()));
            p.line.quote = self.own_quote > 0;
            self.done.push(p);
        }
    }

    fn start_line(&mut self) {
        self.open = true;
        if !self.line.spans.is_empty() || self.line.list.is_some() {
            return;
        }
        let item = self.item.take();
        if self.quote == 0 {
            self.line.line = LineStyle {
                align: self.aligns.iter().rev().find_map(|(_, a)| *a).unwrap_or_default(),
                heading: self.heading,
                quote: self.own_quote > 0,
            };
        }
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
            mono: self.mono > 0,
            size: self.fonts.iter().rev().find_map(|f| f.2).unwrap_or_default(),
            color: self.fonts.iter().rev().find_map(|f| f.0.clone()),
            highlight: self.fonts.iter().rev().find_map(|f| f.1.clone()),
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
        self.end_table();
        if self.done.is_empty() {
            self.done.push(Paragraph::default());
        }
        RichText { paragraphs: self.done }
    }
}

/// Alignment in the attributes of a tag, if it is one of those of [`Align`].
fn align_of(attrs: &str) -> Option<Align> {
    let css = attr(attrs, "style").and_then(|s| css_value(&s, "text-align"));
    let value = css.or_else(|| attr(attrs, "align"))?;
    Align::ALL.into_iter().find(|a| value.eq_ignore_ascii_case(a.css()))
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
        let p = |list, spans| Paragraph { list, spans, ..Default::default() };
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

    fn line(align: Align, heading: u8, quote: bool, t: &str, style: Style) -> Paragraph {
        Paragraph {
            line: LineStyle { align, heading, quote },
            spans: vec![text(t, style)],
            ..Default::default()
        }
    }

    fn cell(t: &str) -> Cell {
        RichText::from_plain(t).paragraphs
    }

    /// Everything the formatting bar can do.
    fn advanced() -> RichText {
        let n = Style::default;
        let mut item = line(Align::Left, 0, true, "punto", n());
        item.list = Some(ListKind::Bullet);
        let colors = Style {
            color: Some("#c01c28".into()),
            highlight: Some("#f9f06b".into()),
            size: Size::Large,
            bold: true,
            ..n()
        };
        let mut table = Table::new(3, 2);
        table.header = true;
        table.rows[0] = vec![cell("Concepto"), cell("Precio")];
        table.rows[1] =
            vec![cell("Diseño\ny pruebas"), vec![line(Align::Right, 0, false, "20 €", n())]];
        table.rows[2][0][0].list = Some(ListKind::Numbered);
        table.rows[2][0][0].push_text("uno", &colors);
        RichText {
            paragraphs: vec![
                line(Align::Center, 1, false, "Título", n()),
                line(Align::Left, 3, false, "Sección", n()),
                line(Align::Right, 0, false, "derecha", colors),
                line(Align::Left, 0, true, "Cita del usuario", Style { mono: true, ..n() }),
                line(Align::Center, 0, true, "> centrada", n()),
                item,
                Paragraph::of_block(Block::Table(table)),
                Paragraph::of_block(Block::Rule),
                line(Align::Left, 0, false, "fin", Style { size: Size::Small, ..n() }),
                line(Align::Left, 0, false, "> del original", n()),
            ],
        }
    }

    #[test]
    fn advanced_roundtrip() {
        let r = advanced();
        let html = r.to_html();
        assert_eq!(RichText::from_html(&html), r, "{html}");
        assert!(html.contains("<h1 style=\"margin:0;text-align:center\">Título</h1>"), "{html}");
        for p in &r.paragraphs[..9] {
            assert!(p.is_formatted(), "{p:?}");
        }
    }

    #[test]
    fn advanced_plain() {
        assert_eq!(
            advanced().to_plain(),
            "Título\nSección\nderecha\n> Cita del usuario\n> > centrada\n> • punto\n\
             | Concepto         | Precio |\n\
             |------------------|--------|\n\
             | Diseño y pruebas | 20 €   |\n\
             | 1. uno           |        |\n\
             ----------------------------------------\nfin\n> del original"
        );
        let cell = advanced().for_cell();
        assert!(cell.paragraphs.iter().all(|p| p.block == Block::Text));
        assert_eq!(cell.to_plain(), advanced().to_plain());
    }

    #[test]
    fn tables_of_other_programs() {
        // Without closing tags, with a title, short rows and another table inside.
        let r = RichText::from_html(
            "<p align=right>a</p><ul><li>uno<table><caption>Precios</caption><tr><th>A<th>B<tr>\
             <td>1<table><tr><td>x</td><td>y</td></tr></table></table></li><li>dos</li></ul>",
        );
        assert_eq!(r.paragraphs[0].line.align, Align::Right);
        let table = r.paragraphs.iter().find_map(|p| match &p.block {
            Block::Table(t) => Some(t),
            _ => None,
        });
        let table = table.unwrap();
        assert!(table.header);
        assert_eq!((table.rows.len(), table.rows[1].len()), (2, 2));
        let plain = r.to_plain();
        assert!(
            plain.contains("Precios\n| A     | B |\n") && plain.contains("| 1 x y |   |"),
            "{plain}"
        );
        assert!(plain.ends_with("• dos"), "{plain}");
        // Colours are checked: nothing else gets into the HTML.
        let r = RichText::from_html(
            "<span style='color: RGB(1, 2,3); background:url(x)'>a</span><font color=red>b</font>\
             <span style=\"color:#12;font-size:99px\">c</span>",
        );
        let html = r.to_html();
        assert!(html.contains("color:#010203\">a") && html.contains("color:#ff0000\">b"), "{html}");
        assert!(!html.contains("url") && !html.contains("99px"), "{html}");
        for s in
            ["<table>", "<table><tr><td>a", "</table></td>", "<td>x", "<table>a</table>", "<h1>"]
        {
            RichText::from_html(s);
        }
        assert_eq!(RichText::from_html("<table><tr><td>a").to_plain(), "| a |");
        assert_eq!(RichText::from_html("<table>a</table>").to_plain(), "a");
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
