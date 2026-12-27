// SPDX-License-Identifier: GPL-3.0-or-later
//! Drafts of a reply, a reply to all and a forward.

use crate::{Address, MessageSummary, OutgoingMessage, quote, thread::strip_prefixes};
use rustlook_i18n::{tr, trf};

/// Reply to `m` quoting `body`. `reply_to` is the original's Reply-To header; `own`, the
/// addresses of the user, who is never written to when replying to all.
pub fn reply(
    m: &MessageSummary,
    body: &str,
    reply_to: &[Address],
    own: &[String],
    all: bool,
) -> OutgoingMessage {
    let is_own = |a: &Address| own.iter().any(|o| o.eq_ignore_ascii_case(&a.email));
    let sent_by_me = m.from.as_ref().is_some_and(is_own);
    let mut to = Vec::new();
    if !reply_to.is_empty() {
        add_new(&mut to, &[], reply_to);
    } else if sent_by_me && !m.to.is_empty() {
        // Going on with something of ours: to whoever received it, not to ourselves.
        add_new(&mut to, &[], &m.to);
    } else {
        add_new(&mut to, &[], m.from.as_slice());
    }
    let mut cc = Vec::new();
    if all {
        add_new(&mut to, &[], &m.to);
        add_new(&mut cc, &to, &m.cc);
        let others = |l: &[Address]| l.iter().filter(|a| !is_own(a)).cloned().collect::<Vec<_>>();
        let (other_to, other_cc) = (others(&to), others(&cc));
        // A message only to ourselves is still answered to ourselves.
        if other_to.is_empty() && other_cc.is_empty() {
            to.truncate(1);
            cc.clear();
        } else {
            (to, cc) = (other_to, other_cc);
        }
    }

    let subject = if m.subject.to_lowercase().starts_with("re:") {
        m.subject.clone()
    } else {
        format!("Re: {}", m.subject)
    };
    let quoted = body.lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n");
    OutgoingMessage {
        to,
        cc,
        subject,
        body_text: citation(m, &quoted),
        in_reply_to: m.message_id.clone(),
        references: references(m),
        ..Default::default()
    }
}

/// HTML version of a [`reply`] whose quote keeps its formatting. `original` comes from
/// [`quote::clean`].
pub fn reply_html(m: &MessageSummary, original: &str) -> String {
    quote::join(NOTHING, &quote::cited(citation(m, "").trim(), original))
}

/// Like [`reply_html`], for a [`forward`].
pub fn forward_html(m: &MessageSummary, original: &str) -> String {
    quote::join(NOTHING, &quote::forwarded(&forward_header(m), original))
}

/// What the user has written so far.
const NOTHING: &str = "<html><body>\n</body></html>\n";

fn citation(m: &MessageSummary, quoted: &str) -> String {
    let who = m
        .from
        .as_ref()
        .map(|a| a.name.clone().unwrap_or_else(|| a.email.clone()))
        .unwrap_or_default();
    trf!(
        "\n\nOn {date}, {who} wrote:\n{quoted}\n",
        date = local_date(m),
        who = who,
        quoted = quoted
    )
}

/// Forward of `m`, without recipients or attachments. It has References but not In-Reply-To: it
/// stays in the conversation without marking the original as answered.
pub fn forward(m: &MessageSummary, body: &str) -> OutgoingMessage {
    OutgoingMessage {
        subject: format!("Fwd: {}", strip_prefixes(&m.subject)),
        body_text: format!("\n\n{}\n\n{body}", forward_header(m)),
        references: references(m),
        ..Default::default()
    }
}

fn forward_header(m: &MessageSummary) -> String {
    let mut header = vec![
        tr("---------- Forwarded message ----------").to_string(),
        trf!("From: {from}", from = join_addresses(m.from.as_slice())),
        trf!("Date: {date}", date = local_date(m)),
        trf!("Subject: {subject}", subject = m.subject),
        trf!("To: {to}", to = join_addresses(&m.to)),
    ];
    if !m.cc.is_empty() {
        header.push(trf!("Cc: {cc}", cc = join_addresses(&m.cc)));
    }
    header.join("\n")
}

/// Addresses as written in a recipients field.
pub fn join_addresses(list: &[Address]) -> String {
    list.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
}

/// Adds to `out` the addresses that are neither there nor in `other`.
fn add_new(out: &mut Vec<Address>, other: &[Address], list: &[Address]) {
    for a in list {
        if !out.iter().chain(other).any(|o| o.email.eq_ignore_ascii_case(&a.email)) {
            out.push(a.clone());
        }
    }
}

/// RFC 5322: the original's References plus its Message-ID, to keep the thread.
fn references(m: &MessageSummary) -> Vec<String> {
    m.references.iter().cloned().chain(m.message_id.clone()).collect()
}

fn local_date(m: &MessageSummary) -> String {
    m.date.with_timezone(&chrono::Local).format(tr("%d/%m/%Y at %H:%M")).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_address_list;

    fn list(s: &str) -> Vec<Address> {
        parse_address_list(s).unwrap()
    }

    fn message(from: &str, to: &str, cc: &str) -> MessageSummary {
        MessageSummary {
            id: 1,
            folder_id: 1,
            uid: 1,
            message_id: Some("<b@x.es>".into()),
            in_reply_to: None,
            references: vec!["<a@x.es>".into()],
            subject: "Informe".into(),
            from: list(from).pop(),
            to: list(to),
            cc: list(cc),
            date: chrono::Utc::now(),
            flags: Default::default(),
            size: 0,
            snippet: String::new(),
            has_attachments: false,
            labels: vec![],
            snoozed_until: None,
            returned_at: None,
        }
    }

    /// Recipients (To, Cc) of a reply from ana@x.es, who also has ana@casa.es.
    fn recipients(m: &MessageSummary, reply_to: &str, all: bool) -> (String, String) {
        let own = ["ana@x.es".to_string(), "ana@casa.es".to_string()];
        let r = reply(m, "hola", &list(reply_to), &own, all);
        (join_addresses(&r.to), join_addresses(&r.cc))
    }

    fn pair(to: &str, cc: &str) -> (String, String) {
        (to.into(), cc.into())
    }

    #[test]
    fn reply_goes_to_the_sender_or_reply_to() {
        let m = message("Luis <luis@x.es>", "ana@x.es, bea@x.es", "eva@x.es");
        assert_eq!(recipients(&m, "", false), pair("Luis <luis@x.es>", ""));
        assert_eq!(recipients(&m, "soporte@x.es", false), pair("soporte@x.es", ""));
    }

    #[test]
    fn reply_all_leaves_us_out_and_does_not_repeat() {
        let m = message(
            "Luis <luis@x.es>",
            "ANA@x.es, bea@x.es, Luis@x.es",
            "eva@x.es, Bea@x.es, ana@casa.es",
        );
        assert_eq!(recipients(&m, "", true), pair("Luis <luis@x.es>, bea@x.es", "eva@x.es"));
        // Reply-To replaces the sender.
        assert_eq!(recipients(&m, "eva@x.es", true), pair("eva@x.es, bea@x.es, Luis@x.es", ""));
    }

    #[test]
    fn replying_to_our_own_messages() {
        let m = message("ana@x.es", "luis@x.es", "eva@x.es");
        assert_eq!(recipients(&m, "", false), pair("luis@x.es", ""));
        assert_eq!(recipients(&m, "", true), pair("luis@x.es", "eva@x.es"));
        let note = message("ana@x.es", "ana@x.es", "ana@casa.es");
        assert_eq!(recipients(&note, "", false), pair("ana@x.es", ""));
        assert_eq!(recipients(&note, "", true), pair("ana@x.es", ""));
    }

    #[test]
    fn reply_keeps_subject_quote_and_thread() {
        let mut m = message("luis@x.es", "ana@x.es", "");
        let r = reply(&m, "uno\ndos", &[], &[], false);
        assert_eq!(r.subject, "Re: Informe");
        assert!(r.body_text.contains("> uno\n> dos\n"), "{}", r.body_text);
        assert_eq!(r.in_reply_to.as_deref(), Some("<b@x.es>"));
        assert_eq!(r.references, ["<a@x.es>", "<b@x.es>"]);
        m.subject = "RE: Informe".into();
        assert_eq!(reply(&m, "", &[], &[], false).subject, "RE: Informe");
    }

    #[test]
    fn forward_carries_the_original_header() {
        let mut m = message("Luis <luis@x.es>", "ana@x.es", "eva@x.es");
        m.subject = "RV: Informe".into();
        let f = forward(&m, "uno\ndos");
        assert_eq!(f.subject, "Fwd: Informe");
        assert!(f.to.is_empty() && f.cc.is_empty() && f.in_reply_to.is_none());
        assert_eq!(f.references, ["<a@x.es>", "<b@x.es>"]);
        for part in ["Luis <luis@x.es>", "ana@x.es", "eva@x.es", "RV: Informe", "\n\nuno\ndos"] {
            assert!(f.body_text.contains(part), "{part}: {}", f.body_text);
        }
    }

    #[test]
    fn the_plain_and_html_versions_match() {
        let m = message("Luis <luis@x.es>", "ana@x.es", "eva@x.es");
        let reply_text = reply(&m, "uno", &[], &[], false).body_text;
        let forward_text = forward(&m, "uno").body_text;
        for (text, html) in [
            (reply_text, reply_html(&m, "<p><b>uno</b></p>")),
            (forward_text, forward_html(&m, "<p><b>uno</b></p>")),
        ] {
            let (own, original) = quote::split(&html, |_| true).unwrap();
            assert!(!crate::rich::RichText::from_html(&own).has_text(), "{own}");
            assert!(original.contains("<b>uno</b>"), "{original}");
            assert_eq!(quote::plain(&text, &original), text.trim_start());
        }
    }
}
