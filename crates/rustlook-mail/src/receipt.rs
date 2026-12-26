// SPDX-License-Identifier: GPL-3.0-or-later
//! Read receipts (MDN, RFC 8098): who asks for one, building it and reading the ones received.

use crate::smtp::{self, mailbox};
use crate::{Error, Result, parse};
use lettre::Message;
use lettre::message::header::{
    self, ContentTransferEncoding, ContentType, HeaderName, HeaderValue,
};
use lettre::message::{Body, SinglePart};
use mail_parser::{MessageParser, MimeHeaders};
use rustlook_core::{Address, ReceiptKind};

const REQUEST: &str = "Disposition-Notification-To";
/// More addresses than this is not someone wanting to know if they were read.
const MAX_ADDRESSES: usize = 5;
/// Longest value copied from the original: lines have a limit.
const MAX_VALUE: usize = 500;

/// Header that asks for a receipt, with the address it should go to.
#[derive(Clone)]
pub(crate) struct Request(pub String);

impl header::Header for Request {
    fn name() -> HeaderName {
        HeaderName::new_from_ascii_str(REQUEST)
    }
    fn parse(s: &str) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Self(s.into()))
    }
    fn display(&self) -> HeaderValue {
        HeaderValue::new(Self::name(), self.0.clone())
    }
}

/// Does the message ask for a receipt? For messages of ours: no other checks are made.
pub fn is_requested(raw: &[u8]) -> bool {
    parse::header(raw, REQUEST).is_some_and(|v| !v.is_empty())
}

/// Where the message asks to send a receipt. Empty if it does not ask, or if none can be sent.
pub fn requested_by(raw: &[u8]) -> Vec<Address> {
    let Some(value) = parse::header(raw, REQUEST) else { return Vec::new() };
    // A receipt is never answered with another one, and a condition we do not understand must be
    // respected by not sending anything.
    let conditions = parse::header(raw, "Disposition-Notification-Options").unwrap_or_default();
    let conditions: String = conditions.split_whitespace().collect();
    if is_receipt(raw) || conditions.to_ascii_lowercase().contains("=required") {
        return Vec::new();
    }
    let mut list: Vec<Address> = Vec::new();
    for a in parse::reply_to(format!("Reply-To: {value}\r\n\r\n").as_bytes()) {
        if !list.iter().any(|b| b.email.eq_ignore_ascii_case(&a.email)) {
            list.push(a);
        }
    }
    if list.len() > MAX_ADDRESSES { Vec::new() } else { list }
}

/// Is the message itself a read receipt?
pub fn is_receipt(raw: &[u8]) -> bool {
    let Some(msg) = MessageParser::default().parse_headers(raw) else { return false };
    msg.content_type().is_some_and(|c| {
        c.ctype().eq_ignore_ascii_case("multipart")
            && c.subtype().is_some_and(|s| s.eq_ignore_ascii_case("report"))
            && c.attribute("report-type")
                .is_some_and(|t| t.eq_ignore_ascii_case("disposition-notification"))
    })
}

/// Receipt received: the Message-ID it is about, with `<>`, and what it says.
pub fn read(raw: &[u8]) -> Option<(String, ReceiptKind)> {
    if !is_receipt(raw) {
        return None;
    }
    let msg = MessageParser::default().parse(raw)?;
    let part = msg.parts.iter().find(|p| {
        p.content_type().is_some_and(|c| {
            c.ctype().eq_ignore_ascii_case("message")
                && c.subtype().is_some_and(|s| {
                    s.eq_ignore_ascii_case("disposition-notification")
                        || s.eq_ignore_ascii_case("global-disposition-notification")
                })
        })
    })?;
    // Its fields are written like headers.
    let fields = part.contents();
    let id = parse::header(fields, "Original-Message-ID")?;
    let id = id.trim_matches(|c: char| c.is_whitespace() || c == '<' || c == '>');
    let disposition = parse::header(fields, "Disposition")?;
    // "manual-action/MDN-sent-manually; displayed/modifier"
    let kind = disposition.split_once(';')?.1.split(['/', ',']).next()?.trim().to_lowercase();
    if id.is_empty() {
        return None;
    }
    Some((format!("<{id}>"), ReceiptKind::parse(&kind)?))
}

/// What a receipt says.
pub struct Contents<'a> {
    pub to: &'a [Address],
    pub subject: String,
    /// Explanation for people.
    pub text: String,
    /// Message-ID of the original, with `<>`.
    pub original_id: &'a str,
    /// Raw original, for the headers that have to be copied.
    pub original: &'a [u8],
    /// Name the program and its version.
    pub user_agent: bool,
}

/// Builds the receipt saying that the user, `from`, has seen the message. It must be sent with
/// [`smtp::send_receipt`].
pub fn build(from: &Address, c: &Contents) -> Result<Message> {
    let mut fields = String::new();
    let mut field = |name: &str, value: &str| {
        let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
        if !value.is_empty() && value.is_ascii() && value.len() <= MAX_VALUE {
            fields.push_str(&format!("{name}: {value}\r\n"));
        }
    };
    if c.user_agent {
        field("Reporting-UA", concat!("Rustlook; Rustlook/", env!("CARGO_PKG_VERSION")));
    }
    if let Some(r) = parse::header(c.original, "Original-Recipient") {
        field("Original-Recipient", &r);
    }
    field("Final-Recipient", &format!("rfc822;{}", from.email));
    field("Original-Message-ID", c.original_id);
    field("Disposition", "manual-action/MDN-sent-manually; displayed");

    // `lettre` has no multipart/report. In quoted-printable the text is plain ASCII, so the
    // whole body can go as it is.
    let text = SinglePart::builder()
        .header(ContentType::TEXT_PLAIN)
        .header(ContentTransferEncoding::QuotedPrintable)
        .body(c.text.clone())
        .formatted();
    let text = String::from_utf8(text).map_err(|e| Error::Build(e.to_string()))?;
    let boundary = format!("=_{}", smtp::unique_id());
    let body = format!(
        "--{boundary}\r\n{}\r\n--{boundary}\r\n\
         Content-Type: message/disposition-notification\r\n\r\n{fields}\r\n--{boundary}--\r\n",
        text.trim_end()
    );
    let kind =
        format!("multipart/report; report-type=disposition-notification; boundary=\"{boundary}\"");
    let kind = ContentType::parse(&kind).map_err(|e| Error::Build(e.to_string()))?;

    let mut b = Message::builder().from(mailbox(from)?).subject(c.subject.clone());
    for a in c.to {
        b = b.to(mailbox(a)?);
    }
    b.in_reply_to(c.original_id.into())
        .references(c.original_id.into())
        .message_id(Some(smtp::new_message_id(from)))
        .header(kind)
        // A multipart cannot be encoded as a whole, which `lettre` would do with long lines.
        .body(Body::dangerous_pre_encoded(body.into_bytes(), ContentTransferEncoding::SevenBit))
        .map_err(|e| Error::Build(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(email: &str) -> Address {
        Address { name: None, email: email.into() }
    }

    #[test]
    fn reads_who_asks_for_it() {
        let ask = |headers: &str| {
            let raw = format!("From: a@example.org\r\n{headers}\r\n\r\nHola");
            requested_by(raw.as_bytes()).into_iter().map(|a| a.email).collect::<Vec<_>>()
        };
        assert!(ask("Subject: x").is_empty());
        assert_eq!(
            ask(
                "Disposition-Notification-To: =?UTF-8?Q?Jos=C3=A9?= <j@example.org>,\r\n J@example.org"
            ),
            ["j@example.org"]
        );
        let to = "Disposition-Notification-To: a@example.org\r\n";
        assert_eq!(ask(&format!("{to}Disposition-Notification-Options: x=optional,1")).len(), 1);
        assert!(ask(&format!("{to}Disposition-Notification-Options: x = required,1")).is_empty());
        let many: Vec<_> = (0..20).map(|i| format!("v{i}@example.org")).collect();
        assert!(ask(&format!("Disposition-Notification-To: {}", many.join(", "))).is_empty());
        assert!(
            ask(&format!(
                "{to}Content-Type: multipart/report; report-type=disposition-notification; \
                 boundary=x"
            ))
            .is_empty(),
            "a receipt does not get another one"
        );
    }

    #[test]
    fn builds_and_reads_a_receipt() {
        let original = b"Original-Recipient: rfc822;ventas@example.com\r\nSubject: x\r\n\r\nx";
        let long_id = format!("<{}@example.org>", "a".repeat(100));
        let from = Address { name: Some("Ana Pérez".into()), email: "ana@example.com".into() };
        let mut c = Contents {
            to: &[address("jose@example.org")],
            subject: "Leído: Reunión".into(),
            text: "Se mostró tu mensaje «Reunión».\n\nEs una línea larga. ".repeat(20),
            original_id: &long_id,
            original,
            user_agent: true,
        };
        let raw = String::from_utf8(build(&from, &c).unwrap().formatted()).unwrap();
        assert!(raw.contains("Content-Transfer-Encoding: 7bit"), "{raw}");
        assert!(raw.contains("Original-Recipient: rfc822;ventas@example.com\r\n"));
        assert!(raw.contains("Final-Recipient: rfc822;ana@example.com\r\n"));
        assert!(raw.contains("Reporting-UA: Rustlook"));
        assert!(raw.is_ascii());
        let read = read(raw.as_bytes());
        assert_eq!(read, Some((long_id.clone(), ReceiptKind::Displayed)));
        let m = parse::parse_message(1, Default::default(), 0, None, raw.as_bytes());
        assert_eq!(m.subject, "Leído: Reunión");
        assert!(m.body_text.unwrap().starts_with("Se mostró tu mensaje «Reunión»."));
        assert!(m.attachments.is_empty(), "{:?}", m.attachments);

        c.user_agent = false;
        let raw = String::from_utf8(build(&from, &c).unwrap().formatted()).unwrap();
        assert!(!raw.contains("Rustlook/"), "{raw}");
    }

    #[test]
    fn reads_receipts_of_other_programs() {
        let receipt = |disposition: &str| {
            let raw = format!(
                "From: b@example.org\r\nMIME-Version: 1.0\r\n\
                 Content-Type: multipart/report; report-type=\"disposition-notification\";\r\n\
                 \tboundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nLeido\r\n\
                 --B\r\nContent-Type: message/disposition-notification\r\n\r\n\
                 Reporting-UA: x\r\nFinal-Recipient: rfc822; b@example.org\r\n\
                 Original-Message-ID: <1@example.com>\r\nDisposition: {disposition}\r\n\r\n--B--\r\n"
            );
            read(raw.as_bytes()).map(|(id, kind)| {
                assert_eq!(id, "<1@example.com>");
                kind
            })
        };
        let displayed = Some(ReceiptKind::Displayed);
        assert_eq!(receipt("automatic-action/MDN-sent-automatically; displayed"), displayed);
        assert_eq!(receipt("manual-action/MDN-sent-manually;Displayed/error"), displayed);
        assert_eq!(receipt("a/b; deleted"), Some(ReceiptKind::Deleted));
        assert_eq!(receipt("a/b; denied"), None);
        assert_eq!(read(b"Subject: x\r\n\r\nDisposition: a/b; displayed"), None);
    }
}
