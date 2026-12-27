// SPDX-License-Identifier: GPL-3.0-or-later
//! The original message inside a reply or a forward, with its formatting.
//!
//! It was written by somebody else and goes out in a message of the user, so it is cleaned first:
//! no scripts, forms, tracking pixels or styles that could reach outside the quote.

use crate::AttachmentData;
use crate::rich::{attr, escape, tag_end};
use ammonia::Builder;
use css_inline::{CssInliner, TagHandling};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// Bigger originals are quoted as text.
const MAX_SIZE: usize = 4 * 1024 * 1024;
/// Tags inside each other. Real messages have a few dozen; with many thousands, reading them
/// takes minutes.
const MAX_DEPTH: usize = 1000;

/// Start of the original in the messages written here. The class tells it apart from what the
/// user wrote when a draft is opened again.
const START: &str = "<div class=\"rustlook-quote\"><br>\n";
const END: &str = "</div>\n";
const BODY_END: &str = "</body></html>";

/// Neither `position` nor anything that loads files.
const STYLES: &[&str] = &[
    "background",
    "background-color",
    "border",
    "border-bottom",
    "border-bottom-color",
    "border-bottom-style",
    "border-bottom-width",
    "border-collapse",
    "border-color",
    "border-left",
    "border-left-color",
    "border-left-style",
    "border-left-width",
    "border-radius",
    "border-right",
    "border-right-color",
    "border-right-style",
    "border-right-width",
    "border-spacing",
    "border-style",
    "border-top",
    "border-top-color",
    "border-top-style",
    "border-top-width",
    "border-width",
    "box-sizing",
    "clear",
    "color",
    "direction",
    "display",
    "float",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-variant",
    "font-weight",
    "height",
    "letter-spacing",
    "line-height",
    "list-style",
    "list-style-position",
    "list-style-type",
    "margin",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-top",
    "max-height",
    "max-width",
    "min-height",
    "min-width",
    "opacity",
    "overflow",
    "padding",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "table-layout",
    "text-align",
    "text-decoration",
    "text-indent",
    "text-transform",
    "vertical-align",
    "visibility",
    "white-space",
    "width",
    "word-break",
    "word-spacing",
    "word-wrap",
    "overflow-wrap",
];

static CLEANER: LazyLock<Builder<'static>> = LazyLock::new(|| {
    let mut b = Builder::default();
    b.add_tags(["font", "center", "big", "u", "s", "strike"])
        .clean_content_tags(HashSet::from(["script", "style", "title"]))
        .add_generic_attributes([
            "align", "bgcolor", "dir", "height", "lang", "style", "title", "valign", "width",
        ])
        .tag_attributes(HashMap::from([
            ("a", HashSet::from(["href"])),
            ("blockquote", HashSet::from(["type"])),
            ("font", HashSet::from(["color", "face", "size"])),
            ("img", HashSet::from(["alt", "border", "src"])),
            ("ol", HashSet::from(["start", "type"])),
            ("table", HashSet::from(["border", "cellpadding", "cellspacing"])),
            ("td", HashSet::from(["colspan", "nowrap", "rowspan"])),
            ("th", HashSet::from(["colspan", "nowrap", "rowspan"])),
            ("ul", HashSet::from(["type"])),
        ]))
        .url_schemes(HashSet::from(["cid", "data", "http", "https", "mailto", "tel"]))
        .link_rel(None)
        .filter_style_properties(STYLES.iter().copied().collect())
        .attribute_filter(|tag, name, value| match name {
            "style" => {
                let style = safe_style(value);
                (!style.is_empty()).then_some(Cow::Owned(style))
            }
            "src" | "href" if is_scheme(value, "data:") => {
                const IMAGES: [&str; 4] =
                    ["data:image/png", "data:image/jpeg", "data:image/gif", "data:image/webp"];
                let image = tag == "img" && IMAGES.iter().any(|i| is_scheme(value, i));
                image.then_some(Cow::Borrowed(value))
            }
            _ => Some(Cow::Borrowed(value)),
        });
    b
});

fn is_scheme(url: &str, scheme: &str) -> bool {
    url.trim_start().get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme))
}

/// Removes the declarations that load something or that could cover what is around the quote.
fn safe_style(style: &str) -> String {
    let safe = |d: &&str| {
        let d = d.to_ascii_lowercase();
        let Some((name, value)) = d.split_once(':') else { return false };
        // With a backslash, a name can be written without its letters.
        let loads = ["url", "image", "expression", "\\", "/*"].iter().any(|w| value.contains(w));
        let moves =
            name.trim().starts_with("margin") && (value.contains('-') || value.contains('('));
        !loads && !moves
    };
    declarations(style).into_iter().filter(safe).collect::<Vec<_>>().join(";")
}

/// Splits a style at its `;`, except those between quotes or parentheses.
fn declarations(style: &str) -> Vec<&str> {
    let (mut out, mut start, mut depth, mut quote) = (Vec::new(), 0, 0usize, None);
    for (i, c) in style.char_indices() {
        match (quote, c) {
            (Some(q), c) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, ';') if depth == 0 => {
                out.push(style[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(style[start..].trim());
    out
}

/// Is `a` one of the images embedded in `html`?
pub fn shows(html: &str, a: &AttachmentData) -> bool {
    // As written in the attribute: `x` is not the image of `cid:x2`.
    a.content_id.as_ref().is_some_and(|id| html.contains(&format!("\"cid:{}\"", escape(id))))
}

/// Prepares the HTML of a received message to be quoted. `has_image` says whether the image with
/// a Content-ID will go in the message. `None` if there is nothing to quote or it is too big.
pub fn clean(html: &str, has_image: impl Fn(&str) -> bool) -> Option<String> {
    if !is_reasonable(html) {
        return None;
    }
    // The rules of `<style>` go to each element: a quote cannot have its own.
    let inliner = CssInliner::options()
        .style_tags(TagHandling::Inline)
        // Neither web pages nor files of this computer.
        .link_tags(TagHandling::Remove)
        .resolve_css_variables(true)
        .build();
    let inlined = inliner.inline(html).ok();
    let fragment = inlined.as_deref().and_then(body_as_div);
    let out = sanitize(fragment.as_deref().unwrap_or(html), has_image);
    let shows = out.contains("<img") || crate::rich::RichText::from_html(&out).has_text();
    shows.then_some(out)
}

fn is_reasonable(html: &str) -> bool {
    // Nobody closes these, and they do not go inside each other.
    const UNCLOSED: &[&str] = &[
        "area", "base", "br", "col", "dd", "dt", "hr", "img", "input", "li", "link", "meta",
        "option", "p", "td", "th", "tr", "wbr",
    ];
    if html.len() > MAX_SIZE {
        return false;
    }
    let (mut depth, mut rest) = (0usize, html);
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let closing = rest.starts_with('/');
        let name = rest.trim_start_matches('/');
        let len = name.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(name.len());
        let name = &name[..len];
        if name.is_empty() || UNCLOSED.iter().any(|u| u.eq_ignore_ascii_case(name)) {
            continue;
        }
        depth = if closing { depth.saturating_sub(1) } else { depth + 1 };
        if depth > MAX_DEPTH {
            return false;
        }
    }
    true
}

/// The content of `<body>`, in a `<div>` with its colors and fonts.
fn body_as_div(html: &str) -> Option<String> {
    let body = &html[html.find("<body")?..];
    let end = tag_end(body)?;
    let attrs = &body["<body".len()..end];
    let content = &body[end + 1..];
    let content = &content[..content.rfind("</body>").unwrap_or(content.len())];
    let mut style = attr(attrs, "style").unwrap_or_default();
    for (name, property) in [("bgcolor", "background-color"), ("text", "color")] {
        if let Some(color) = attr(attrs, name) {
            style = format!("{property}:{color};{style}");
        }
    }
    Some(format!("<div style=\"{}\">{content}</div>", escape(&style)))
}

/// Cleans HTML whose styles are already in each element. Cleaning again changes nothing.
fn sanitize(html: &str, has_image: impl Fn(&str) -> bool) -> String {
    let clean = CLEANER.clean(html).to_string();
    let mut out = String::with_capacity(clean.len());
    let mut rest = clean.as_str();
    while let Some(i) = rest.find("<img") {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = tag_end(rest) else { break };
        let (tag, after) = rest.split_at(end + 1);
        rest = after;
        let attrs = &tag["<img".len()..end];
        let shown = attr(attrs, "src").is_some_and(|src| match src.strip_prefix("cid:") {
            Some(id) => has_image(id),
            None => true,
        });
        if !shown {
            out.push_str(&escape(&attr(attrs, "alt").unwrap_or_default()));
        } else if !is_pixel(attrs) {
            out.push_str(tag);
        }
    }
    out.push_str(rest);
    out
}

/// An image that cannot be seen: it only tells its owner that the message was opened.
fn is_pixel(attrs: &str) -> bool {
    let tiny = |v: &str| matches!(v.trim().trim_end_matches("px").trim(), "0" | "1");
    let style = attr(attrs, "style").unwrap_or_default();
    let styled = declarations(&style)
        .into_iter()
        .filter_map(|d| d.split_once(':'))
        .any(|(n, v)| matches!(n.trim(), "width" | "height") && tiny(v));
    let sized = ["width", "height"].iter().any(|n| attr(attrs, n).is_some_and(|v| tiny(&v)));
    styled || sized
}

/// The original in a reply, below `intro` ("On…, Ana wrote:"). `html` comes from [`clean`].
pub fn cited(intro: &str, html: &str) -> String {
    format!(
        "<div>{}</div>\n<blockquote type=\"cite\" style=\"margin:0 0 0 0.8ex;\
         border-left:1px solid #ccc;padding-left:1ex\">{html}</blockquote>",
        escape(intro)
    )
}

/// The original in a forward, below the lines of its header. `html` comes from [`clean`].
pub fn forwarded(header: &str, html: &str) -> String {
    let lines: String = header.lines().map(|l| format!("<div>{}</div>\n", escape(l))).collect();
    format!("{lines}<br>\n{html}")
}

/// Puts the original after what the user wrote, which is a page of [`RichText::to_html`].
///
/// [`RichText::to_html`]: crate::rich::RichText::to_html
pub fn join(own: &str, original: &str) -> String {
    let own = own.trim_end();
    let own = own.strip_suffix(BODY_END).unwrap_or(own);
    format!("{own}{START}{original}{END}{BODY_END}\n")
}

/// Undoes [`join`]: what the user wrote and the original, cleaned again because it may come from
/// the mail server. `None` if the message has no original with its formatting.
pub fn split(html: &str, has_image: impl Fn(&str) -> bool) -> Option<(String, String)> {
    // Servers may change the line breaks. What the user writes cannot have this tag, and it is
    // removed from what is quoted: the first one is the good one.
    let (own, original) = html.split_once(START.trim_end())?;
    if !is_reasonable(original) {
        return None;
    }
    let original = original.trim_end();
    let original = original.strip_suffix(BODY_END).unwrap_or(original).trim_end();
    let original = original.strip_suffix(END.trim_end()).unwrap_or(original);
    Some((format!("{own}{BODY_END}\n"), sanitize(original.trim(), has_image)))
}

/// The plain text of the original in `text`, the plain version of a message with `original`.
/// If it is not there, it is taken from the HTML.
pub fn plain(text: &str, original: &str) -> String {
    let from_html = || crate::rich::RichText::from_html(original).to_plain();
    let shown = from_html();
    let first = shown.lines().next().unwrap_or_default();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if !first.is_empty() && line.trim_end() == first {
            return text[start..].replace("\r\n", "\n");
        }
        start += line.len();
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich::RichText;

    fn quoted(html: &str) -> String {
        clean(html, |id| id == "foto").unwrap()
    }

    #[test]
    fn keeps_the_formatting() {
        let out = quoted(
            "<html><head><title>No</title><style>p.MsoNormal{margin:0;font-family:Calibri}\
             @media print{p{color:red}}</style></head>\
             <body bgcolor=\"#112233\" text=\"white\"><p class=MsoNormal>Hola <b>Ana</b><o:p></o:p></p>\
             <table border=1 cellpadding=4 style=\"border-collapse:collapse\"><tr>\
             <td colspan=2 bgcolor=\"#eee\" style=\"color:#f00;padding:8px\">1</td></tr></table>\
             <font color=red size=5>rojo</font><img src=\"cid:foto\" width=200>\
             <img src=\"https://x.es/logo.png\" alt=logo></body></html>",
        );
        for part in [
            "background-color:#112233",
            "color:white",
            "font-family:Calibri",
            "margin:0",
            "<b>Ana</b>",
            "border-collapse:collapse",
            "cellpadding=\"4\"",
            "colspan=\"2\"",
            "padding:8px",
            "<font color=\"red\" size=\"5\">rojo</font>",
            "src=\"cid:foto\"",
            "https://x.es/logo.png",
        ] {
            assert!(out.contains(part), "{part}: {out}");
        }
        for part in ["<style", "class", "No<", "o:p", "@media", "<body"] {
            assert!(!out.contains(part), "{part}: {out}");
        }
    }

    #[test]
    fn removes_what_is_dangerous() {
        let out = quoted(
            "<p onclick=\"x()\" id=a style=\"position:fixed;top:0;margin-top:-900px;color:blue;\
             background:u\\72l(//x.es/a);background:url('https://x.es/b;c');width:9px\">uno</p>\
             <script>alert(1)</script><iframe src=\"https://x.es\"></iframe>\
             <form action=\"https://x.es\"><input name=clave></form>\
             <a href=\"javascript:alert(1)\">dos</a><a href=\"data:text/html,x\">tres</a>\
             <img src=\"data:image/svg+xml,x\" alt=\"<b>\"><img src=\"DATA:image/png;base64,AAAA\">\
             <img src=\"https://x.es/p.gif\" width=1 height=1>\
             <img src=\"https://x.es/q.gif\" style=\"width: 1px\"><img src=\"cid:otra\" alt=\"falta\">\
             <link rel=stylesheet href=\"https://x.es/c.css\"><meta http-equiv=refresh content=0>\
             </div></blockquote></body>fin",
        );
        for bad in [
            "onclick",
            "id=",
            "position",
            "top",
            "-900",
            "url",
            "72l",
            "script",
            "iframe",
            "form",
            "input",
            "javascript",
            "text/html",
            "svg",
            "p.gif",
            "q.gif",
            "cid:",
            "link",
            "meta",
        ] {
            assert!(!out.contains(bad), "{bad}: {out}");
        }
        for good in
            ["color:blue", "width:9px", "dos", "tres", "&lt;b&gt;", "base64,AAAA", "falta", "fin"]
        {
            assert!(out.contains(good), "{good}: {out}");
        }
        // It cannot close the quote it goes in.
        assert_eq!(out.matches("<div").count(), out.matches("</div>").count(), "{out}");
        assert!(!out.contains("blockquote"), "{out}");
    }

    #[test]
    fn nothing_to_quote() {
        let none = |h: &str| clean(h, |_| false);
        assert_eq!(none(""), None);
        assert_eq!(none("<html><body><p>&nbsp;</p><img src=\"cid:x\"></body></html>"), None);
        assert_eq!(none(&"x".repeat(MAX_SIZE + 1)), None);
        for broken in ["<", "<img", "<body", "<b", "<style>p{", "<p style=\"color:'", "ñ<img src=ñ"]
        {
            none(broken);
        }
    }

    #[test]
    fn survives_a_draft() {
        // A quote inside the quote: only the outer one is ours.
        let inner = join("<html><body>\n<div>antes</div>\n</body></html>\n", &cited("Eva:", "x"));
        let original = cited("El 1, Luis <l@x.es> escribió:", &quoted(&inner));
        let own = RichText::from_plain("Hola\n\n-- \nAna").to_html();
        let html = join(&own, &original);
        assert_eq!(html.matches("rustlook-quote").count(), 1, "{html}");
        for sent in [html.clone(), html.replace('\n', "\r\n")] {
            let (own2, original2) = split(&sent, |_| true).unwrap();
            assert_eq!(RichText::from_html(&own2), RichText::from_html(&own));
            assert_eq!(original2.replace("\r\n", "\n"), original);
        }
        assert_eq!(split(&own, |_| true), None);

        let text = "Hola\n\nEl 1, Luis <l@x.es> escribió:\n> uno\n";
        assert_eq!(plain(text, &original), "El 1, Luis <l@x.es> escribió:\n> uno\n");
        assert!(plain("otra cosa", &original).contains("> antes"));
        assert_eq!(
            forwarded("---\nDe: <a>", "<p>x</p>"),
            "<div>---</div>\n<div>De: &lt;a&gt;</div>\n<br>\n<p>x</p>"
        );
    }

    #[test]
    fn hostile_messages_are_not_read() {
        let deep = |n: usize| format!("{}x", "<div>".repeat(n));
        assert!(clean(&deep(900), |_| true).is_some());
        assert!(clean(&deep(100_000), |_| true).is_none());
        assert!(clean(&"<p>uno<br><img src=x>".repeat(3000), |_| true).is_some());
        assert!(split(&join("", &deep(100_000)), |_| true).is_none());
    }
}
