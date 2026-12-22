// SPDX-License-Identifier: GPL-3.0-or-later
//! Feed lists in OPML (exported by Thunderbird, Feedly, NetNewsWire...).

use crate::{Error, Result};
use quick_xml::escape::escape;
use quick_xml::events::{BytesStart, Event};
use rustlook_i18n::tr;

/// A feed in an OPML list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpmlFeed {
    pub title: String,
    pub xml_url: String,
    pub html_url: Option<String>,
    /// Folder it was in (the `outline` that contains it), if any.
    pub folder: Option<String>,
}

fn attrs(e: &BytesStart) -> Vec<(String, String)> {
    e.attributes()
        .flatten()
        .filter_map(|a| {
            let k = a.key.local_name().as_ref().to_ascii_lowercase();
            Some((k, a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok()?.into_owned()))
        })
        .collect()
}

fn get<'a>(attrs: &'a [(String, String)], k: &str) -> Option<&'a str> {
    attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.trim()).filter(|v| !v.is_empty())
}

/// Reads an OPML list. Nested folders are flattened to the closest one.
pub fn parse_opml(text: &str) -> Result<Vec<OpmlFeed>> {
    let mut reader = quick_xml::Reader::from_str(text);
    let mut folders: Vec<Option<String>> = Vec::new();
    let mut out = Vec::new();
    let mut seen_opml = false;
    loop {
        let ev = reader.read_event().map_err(|e| Error::Opml(e.to_string()))?;
        let (e, empty) = match &ev {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(e) if e.local_name().as_ref().eq_ignore_ascii_case("outline") => {
                folders.pop();
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let name = e.local_name();
        if name.as_ref().eq_ignore_ascii_case("opml") {
            seen_opml = true;
        }
        if !name.as_ref().eq_ignore_ascii_case("outline") {
            continue;
        }
        let a = attrs(e);
        let title = get(&a, "title").or(get(&a, "text")).unwrap_or_default().to_string();
        if let Some(xml) = get(&a, "xmlurl") {
            out.push(OpmlFeed {
                title,
                xml_url: xml.to_string(),
                html_url: get(&a, "htmlurl").map(str::to_string),
                folder: folders.iter().rev().flatten().next().cloned(),
            });
            if !empty {
                folders.push(None);
            }
        } else if !empty {
            folders.push(Some(title).filter(|t| !t.is_empty()));
        }
    }
    if !seen_opml {
        return Err(Error::Opml(tr("the <opml> element is missing").into()));
    }
    Ok(out)
}

/// Writes an OPML 2.0 list, with one folder for each distinct `folder`.
pub fn write_opml(title: &str, feeds: &[OpmlFeed]) -> String {
    let mut s =
        String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n");
    s += &format!("  <head>\n    <title>{}</title>\n  </head>\n  <body>\n", escape(title));
    let outline = |f: &OpmlFeed, indent: &str| {
        let mut o = format!(
            "{indent}<outline type=\"rss\" text=\"{t}\" title=\"{t}\" xmlUrl=\"{x}\"",
            t = escape(f.title.as_str()),
            x = escape(f.xml_url.as_str())
        );
        if let Some(h) = &f.html_url {
            o += &format!(" htmlUrl=\"{}\"", escape(h.as_str()));
        }
        o + "/>\n"
    };
    let mut folders: Vec<&str> = feeds.iter().filter_map(|f| f.folder.as_deref()).collect();
    folders.sort_unstable();
    folders.dedup();
    for f in feeds.iter().filter(|f| f.folder.is_none()) {
        s += &outline(f, "    ");
    }
    for folder in folders {
        s += &format!("    <outline text=\"{0}\" title=\"{0}\">\n", escape(folder));
        for f in feeds.iter().filter(|f| f.folder.as_deref() == Some(folder)) {
            s += &outline(f, "      ");
        }
        s += "    </outline>\n";
    }
    s + "  </body>\n</opml>\n"
}
