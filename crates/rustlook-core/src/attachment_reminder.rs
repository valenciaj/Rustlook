// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds out whether a message being written mentions an attachment.

/// Words looked for by default, in English and Spanish. See [`mention`] for the syntax.
pub const DEFAULT_WORDS: &str = "attach, attached, attaching, attachment, attachments, enclosed, \
                                 adjunt*, anexo, anexos, anexamos";

/// Returns the first mention of an attachment in the subject or in what the user wrote, as
/// written there. `words` is separated by commas; each one may be a phrase, and a final `*`
/// stands for any ending. The quoted or forwarded message, the signature and web addresses do
/// not count, nor does the subject of a reply or a forward, which somebody else wrote.
pub fn mention(subject: &str, body: &str, words: &str) -> Option<String> {
    let patterns: Vec<(Vec<String>, bool)> = words
        .split(',')
        .map(|w| {
            let w = w.trim();
            (tokens(w).map(str::to_lowercase).collect(), w.ends_with('*'))
        })
        .filter(|(w, _): &(Vec<String>, bool)| !w.is_empty())
        .collect();
    let subject = if is_answer(subject) { "" } else { subject };
    let text = format!("{subject}\n\n{}", own_text(body));
    let found: Vec<&str> =
        text.split_whitespace().filter(|w| !w.contains("://")).flat_map(tokens).collect();
    let lower: Vec<String> = found.iter().map(|w| w.to_lowercase()).collect();
    (0..found.len()).find_map(|i| {
        patterns.iter().find_map(|(pattern, open)| {
            let here = lower.get(i..i + pattern.len())?;
            let last = pattern.len() - 1;
            let same = here[..last] == pattern[..last]
                && (here[last] == pattern[last] || *open && here[last].starts_with(&pattern[last]));
            same.then(|| found[i..=i + last].join(" "))
        })
    })
}

fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

fn is_answer(subject: &str) -> bool {
    let subject = subject.trim_start().to_lowercase();
    ["re:", "fw:", "fwd:", "rv:"].iter().any(|p| subject.starts_with(p))
}

/// The body without quotes, signature or forwarded message.
fn own_text(body: &str) -> String {
    let mut own = Vec::new();
    let mut signature = false;
    for line in body.lines() {
        // "---------- Forwarded message", "-----Original Message-----": the rest is not theirs.
        let title = line.trim_start_matches('-');
        if line.len() - title.len() >= 5 && title.contains(char::is_alphabetic) {
            break;
        }
        if line.starts_with('>') {
            // Some people write below the quote, which goes after the signature.
            signature = false;
        } else if line == "-- " {
            signature = true;
        } else if !signature {
            own.push(line);
        }
    }
    own.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(subject: &str, body: &str) -> Option<String> {
        mention(subject, body, DEFAULT_WORDS)
    }

    #[test]
    fn finds_mentions_in_both_languages() {
        assert_eq!(find("", "Hi,\nthe plan is Attached.").as_deref(), Some("Attached"));
        assert_eq!(find("", "See the attachments").as_deref(), Some("attachments"));
        assert_eq!(find("", "Te adjunto la factura").as_deref(), Some("adjunto"));
        assert_eq!(find("", "ADJUNTÁNDOTE el plan").as_deref(), Some("ADJUNTÁNDOTE"));
        assert_eq!(find("Factura adjunta", "Hola").as_deref(), Some("adjunta"));
        assert_eq!(find("Hola", "Nos vemos mañana"), None);
        assert_eq!(find("", "The attaché called"), None);
        assert_eq!(find("", ""), None);
    }

    #[test]
    fn ignores_what_the_user_did_not_write() {
        assert_eq!(find("Re: attached invoice", "Thanks!"), None);
        assert_eq!(find("", "Thanks!\n\nOn 1/2, Ana wrote:\n> It is attached\n>> adjunto"), None);
        assert_eq!(find("", "Hi\n\n-- \nAna\nSee attached disclaimer"), None);
        assert_eq!(find("", "FYI\n\n---------- Forwarded message ---------\nIt is attached"), None);
        assert_eq!(find("", "Look: https://example.com/attachment/1"), None);
        // Written below the quote.
        assert!(find("", "\n\n-- \nAna\n\nOn 1/2:\n> Send it\n\nIt is attached").is_some());
        // A plain separator is not a forwarded message.
        assert!(find("", "Hi\n----------\nIt is attached").is_some());
    }

    #[test]
    fn custom_words_and_phrases() {
        let words = "pièce jointe, ci-joint*, ,*";
        assert_eq!(mention("", "Voir la pièce\njointe", words).as_deref(), Some("pièce jointe"));
        assert_eq!(mention("", "Ci-jointes les photos", words).as_deref(), Some("Ci jointes"));
        assert_eq!(mention("", "une pièce", words), None);
        assert_eq!(mention("", "attached", words), None);
        assert_eq!(mention("", "attached", ""), None);
    }
}
