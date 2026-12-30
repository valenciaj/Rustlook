// SPDX-License-Identifier: GPL-3.0-or-later
//! Address of a link, to show it before opening it.

/// How much to distrust a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LinkRisk {
    #[default]
    None,
    /// It goes to a site that is not the sender's.
    OtherSite,
    /// It is in the list of dangerous sites.
    Dangerous,
}

/// More than fits on any screen; `data:` links can be megabytes long.
const MAX_CHARS: usize = 1000;

/// What to show for a link that the web view has already resolved, or `None` if there is nothing
/// worth showing.
///
/// Like browsers, it leaves out the user name and password: in `https://bank.com@evil.com`, the
/// site is the last part.
pub fn shown_address(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() || url.starts_with("about:") {
        return None;
    }
    let web = ["http://", "https://"]
        .iter()
        .find(|s| url.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s)));
    let (scheme, rest) = url.split_at(web.map_or(0, |s| s.len()));
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let user = rest[..end].rfind('@').filter(|_| web.is_some()).map_or(0, |i| i + 1);
    let shown = scheme.chars().chain(rest[user..].chars());
    // Nothing that breaks the line or changes the order in which it is read.
    let hidden = |c: &char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}')
    };
    Some(shown.filter(|c| !hidden(c)).take(MAX_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_address() {
        for url in ["https://example.com/a?b=c@d#e", "mailto:ana@example.com", "ftp://a@b.c/"] {
            assert_eq!(shown_address(url).as_deref(), Some(url));
        }
        assert_eq!(shown_address("about:blank#top"), None);
        assert_eq!(shown_address(" "), None);
    }

    #[test]
    fn leaves_out_the_user_name() {
        let shown = |u| shown_address(u).unwrap();
        assert_eq!(shown("https://bank.com@evil.com/x"), "https://evil.com/x");
        assert_eq!(shown("HTTPS://bank.com:443@a@evil.com"), "HTTPS://evil.com");
        assert_eq!(shown("https://example.com/@ana"), "https://example.com/@ana");
    }

    #[test]
    fn cannot_be_disguised() {
        assert_eq!(shown_address("https://e.com/\u{202e}moc\n").unwrap(), "https://e.com/moc");
        assert_eq!(shown_address(&format!("data:{}", "ñ".repeat(5000))).unwrap().len(), 1995);
    }
}
