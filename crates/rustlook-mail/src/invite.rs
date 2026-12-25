// SPDX-License-Identifier: GPL-3.0-or-later
//! Meeting invitations by mail (iMIP, RFC 6047): the `text/calendar` part goes next to the text
//! as an alternative, which is where Outlook, Gmail and Apple Mail look for it.

use crate::smtp::{self, mailbox};
use crate::{Error, Result};
use lettre::Message;
use lettre::message::{Attachment, MultiPart, SinglePart, header::ContentType};
use mail_parser::{MessageParser, MimeHeaders};
use rustlook_core::{Address, InvitationMethod, OutgoingMessage};

/// Builds the message with the invitation `ics`. Only the recipients, the subject, the text and
/// the thread of `m` are used.
pub fn build(
    from: &Address,
    m: &OutgoingMessage,
    method: InvitationMethod,
    ics: &str,
) -> Result<Message> {
    let mut b = Message::builder()
        .from(mailbox(from)?)
        .subject(m.subject.clone())
        .message_id(Some(smtp::new_message_id(from)));
    for a in &m.to {
        b = b.to(mailbox(a)?);
    }
    if let Some(id) = &m.in_reply_to {
        b = b.in_reply_to(id.clone());
    }
    for r in &m.references {
        b = b.references(r.clone());
    }
    let calendar =
        ContentType::parse(&format!("text/calendar; charset=utf-8; method={}", method.as_ical()))
            .map_err(|e| Error::Build(e.to_string()))?;
    let alternative = MultiPart::alternative()
        .singlepart(SinglePart::plain(m.body_text.clone()))
        .singlepart(SinglePart::builder().header(calendar).body(ics.to_string()));
    let body = if method == InvitationMethod::Reply {
        alternative
    } else {
        // Also as a file, for programs that do not understand invitations.
        let file = ContentType::parse("application/ics").expect("valid type");
        MultiPart::mixed()
            .multipart(alternative)
            .singlepart(Attachment::new("invite.ics".into()).body(ics.to_string(), file))
    };
    b.multipart(body).map_err(|e| Error::Build(e.to_string()))
}

/// The iCalendar object of a message, if it carries one.
pub fn find_calendar(raw: &[u8]) -> Option<String> {
    let msg = MessageParser::default().parse(raw)?;
    let is = |p: &&mail_parser::MessagePart, main: &str, sub: &str| {
        p.content_type().is_some_and(|c| {
            c.ctype().eq_ignore_ascii_case(main)
                && c.subtype().is_some_and(|s| s.eq_ignore_ascii_case(sub))
        })
    };
    let part = msg
        .parts
        .iter()
        .find(|p| is(p, "text", "calendar"))
        .or_else(|| msg.parts.iter().find(|p| is(p, "application", "ics")))?;
    Some(match part.text_contents() {
        Some(t) => t.to_string(),
        None => String::from_utf8_lossy(part.contents()).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_finds_the_calendar() {
        let from = Address { name: Some("Ana".into()), email: "ana@example.com".into() };
        let m = OutgoingMessage {
            to: vec![Address { name: None, email: "luis@example.com".into() }],
            subject: "Invitación: Reunión".into(),
            body_text: "Reunión de diseño".into(),
            ..Default::default()
        };
        let ics = "BEGIN:VCALENDAR\r\nSUMMARY:Reunión de diseño\r\nEND:VCALENDAR\r\n";
        for method in [InvitationMethod::Request, InvitationMethod::Reply] {
            let raw = build(&from, &m, method, ics).unwrap().formatted();
            let text = String::from_utf8(raw.clone()).unwrap();
            let header = format!("text/calendar; charset=utf-8; method={}", method.as_ical());
            assert!(text.contains(&header), "{text}");
            assert_eq!(text.contains("invite.ics"), method == InvitationMethod::Request);
            assert_eq!(find_calendar(&raw).unwrap().trim(), ics.trim());
            let parsed = crate::parse::parse_message(1, Default::default(), 0, None, &raw);
            assert_eq!(parsed.body_text.unwrap().trim(), "Reunión de diseño");
        }
        assert!(find_calendar(&smtp::build(&from, &m).unwrap().formatted()).is_none());
    }
}
