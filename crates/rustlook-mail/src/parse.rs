// SPDX-License-Identifier: GPL-3.0-or-later
//! Conversion of a raw RFC 5322 message to [`NewMessage`].

use chrono::{DateTime, TimeZone, Utc};
use mail_parser::{MessageParser, MimeHeaders};
use rustlook_core::{Address, AttachmentData, Flags, NewMessage, Priority};

pub fn parse_message(
    uid: u32,
    flags: Flags,
    size: i64,
    internal_date: Option<DateTime<Utc>>,
    raw: &[u8],
) -> NewMessage {
    let Some(msg) = MessageParser::default().parse(raw) else {
        return NewMessage {
            uid,
            message_id: None,
            in_reply_to: None,
            references: vec![],
            subject: String::new(),
            from: None,
            to: vec![],
            cc: vec![],
            date: internal_date.unwrap_or_else(Utc::now),
            flags,
            size,
            body_text: Some(String::from_utf8_lossy(raw).into_owned()),
            body_html: None,
            raw: Some(raw.to_vec()),
            attachments: vec![],
            keywords: vec![],
        };
    };

    let date = msg
        .date()
        .and_then(|d| Utc.timestamp_opt(d.to_timestamp(), 0).single())
        .or(internal_date)
        .unwrap_or_else(Utc::now);

    let has_html = msg.html_bodies().any(|p| p.is_text_html());
    let body_html = if has_html { msg.body_html(0).map(|s| s.into_owned()) } else { None };
    // body_text converts HTML to text if there is no text part: that way search works the same.
    let body_text = msg.body_text(0).map(|s| s.into_owned());

    // Attachments. The Content-ID is only kept if the HTML uses it (embedded image); that way
    // normal attachments that carry a Content-ID still count as attachments.
    let attachments =
        msg.attachments()
            .map(|part| {
                let content_type = part
                    .content_type()
                    .map(|ct| match ct.subtype() {
                        Some(sub) => format!("{}/{}", ct.ctype(), sub),
                        None => ct.ctype().to_string(),
                    })
                    .unwrap_or_else(|| "application/octet-stream".into())
                    .to_lowercase();
                let cid =
                    part.content_id().map(|c| c.trim_matches(['<', '>']).to_string()).filter(|c| {
                        body_html.as_deref().is_some_and(|h| h.contains(&format!("cid:{c}")))
                    });
                let filename = part.attachment_name().map(str::to_string).or_else(|| {
                    part.message().and_then(|m| m.subject()).map(|s| format!("{s}.eml"))
                });
                let data = match part.message() {
                    Some(m) => m.raw_message().to_vec(),
                    None => part.contents().to_vec(),
                };
                AttachmentData { filename, content_type, content_id: cid, data }
            })
            .filter(|a| {
                !is_crypto_part(&a.content_type)
                    // The part of a read receipt meant for programs.
                    && a.content_type != "message/disposition-notification"
            })
            .collect();
    // Encrypted: what is inside is only seen on opening it; these are not attachments.
    let attachments = match crate::secure::detect(raw) {
        Some((_, true)) => Vec::new(),
        _ => attachments,
    };

    NewMessage {
        uid,
        message_id: msg.message_id().map(|s| format!("<{s}>")),
        in_reply_to: msg.in_reply_to().as_text().map(|s| format!("<{s}>")),
        references: match msg.references() {
            mail_parser::HeaderValue::TextList(l) => l.iter().map(|s| format!("<{s}>")).collect(),
            mail_parser::HeaderValue::Text(s) => vec![format!("<{s}>")],
            _ => vec![],
        },
        subject: msg.subject().unwrap_or_default().to_string(),
        from: addrs(msg.from()).into_iter().next(),
        to: addrs(msg.to()),
        cc: addrs(msg.cc()),
        date,
        flags,
        size,
        body_text,
        body_html,
        raw: Some(raw.to_vec()),
        attachments,
        keywords: Vec::new(),
    }
}

/// Addresses of a header, without the entries that have none.
fn addrs(a: Option<&mail_parser::Address>) -> Vec<Address> {
    a.map(|a| {
        a.iter()
            .filter_map(|x| {
                Some(Address {
                    name: x.name().map(str::to_string).filter(|s| !s.is_empty()),
                    email: x.address()?.to_string(),
                })
            })
            .collect()
    })
    .unwrap_or_default()
}

/// Where the sender wants the replies (Reply-To header). Empty: at the sender's address.
pub fn reply_to(raw: &[u8]) -> Vec<Address> {
    let msg = MessageParser::default().parse_headers(raw);
    let mut list = addrs(msg.as_ref().and_then(|m| m.reply_to()));
    list.retain(|a| a.email.contains('@'));
    list
}

/// Priority the sender gave to the message. There are three headers for it, none of them
/// universal: `X-Priority` (1-5), `Importance` (RFC 2156) and `Priority`.
pub fn priority(raw: &[u8]) -> Priority {
    let msg = MessageParser::default().parse_headers(raw);
    let text = |name: &str| {
        let value = msg.as_ref()?.header(name)?.as_text()?;
        Some(value.trim().to_lowercase())
    };
    let given = [
        text("X-Priority").map(|v| match v.as_bytes().first() {
            Some(b'1' | b'2') => Priority::High,
            Some(b'4' | b'5') => Priority::Low,
            _ => Priority::Normal,
        }),
        text("Importance").map(|v| match v.as_str() {
            "high" => Priority::High,
            "low" => Priority::Low,
            _ => Priority::Normal,
        }),
        text("Priority").map(|v| match v.as_str() {
            "urgent" => Priority::High,
            "non-urgent" => Priority::Low,
            _ => Priority::Normal,
        }),
    ];
    let has = |p| given.contains(&Some(p));
    if has(Priority::High) {
        Priority::High
    } else if has(Priority::Low) {
        Priority::Low
    } else {
        Priority::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIMPLE: &[u8] = b"From: =?UTF-8?Q?Jos=C3=A9_P=C3=A9rez?= <jose@example.org>\r\n\
To: Ana <ana@example.com>, bea@example.com\r\n\
Cc: carlos@example.com\r\n\
Subject: =?UTF-8?Q?Reuni=C3=B3n?=\r\n\
Date: Tue, 15 Dec 2026 10:30:00 +0100\r\n\
Message-ID: <abc@example.org>\r\n\
In-Reply-To: <prev@example.org>\r\n\
References: <root@example.org>\r\n <prev@example.org>\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Hola, nos vemos ma\xc3\xb1ana.\r\n";

    #[test]
    fn priorities() {
        for (header, expected) in [
            ("X-Priority: 1 (Highest)", Priority::High),
            ("X-Priority: 3\r\nImportance: High", Priority::High),
            ("Priority: urgent", Priority::High),
            ("importance: low", Priority::Low),
            ("X-Priority: 5", Priority::Low),
            ("X-Priority: 3 (Normal)", Priority::Normal),
            ("X-Mailer: x", Priority::Normal),
        ] {
            let raw =
                format!("From: ana@example.com\r\n{header}\r\nSubject: a\r\n\r\nPriority: x\r\n");
            assert_eq!(priority(raw.as_bytes()), expected, "{header}");
        }
    }

    #[test]
    fn parses_headers_and_text() {
        let m = parse_message(7, Flags::default(), 100, None, SIMPLE);
        assert_eq!(m.uid, 7);
        assert_eq!(m.subject, "Reunión");
        let from = m.from.unwrap();
        assert_eq!(from.name.as_deref(), Some("José Pérez"));
        assert_eq!(from.email, "jose@example.org");
        assert_eq!(m.to.len(), 2);
        assert_eq!(m.cc[0].email, "carlos@example.com");
        assert_eq!(m.message_id.as_deref(), Some("<abc@example.org>"));
        assert_eq!(m.in_reply_to.as_deref(), Some("<prev@example.org>"));
        assert_eq!(m.references, ["<root@example.org>", "<prev@example.org>"]);
        assert_eq!(m.date.to_rfc3339(), "2026-12-15T09:30:00+00:00");
        assert!(m.body_text.unwrap().contains("mañana"));
        assert!(m.body_html.is_none());
    }

    #[test]
    fn reply_to_header() {
        assert!(reply_to(SIMPLE).is_empty());
        let raw =
            b"From: a@example.org\r\nReply-To: Soporte <ayuda@example.org>, b@example.org\r\n\
Subject: Hola\r\n\r\nReply-To: no@example.org\r\n";
        let l = reply_to(raw);
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(l[0].to_string(), "Soporte <ayuda@example.org>");
        assert!(reply_to(b"From: a@example.org\r\nReply-To: <>\r\n\r\nx").is_empty());
    }

    #[test]
    fn attachments_and_inline_images() {
        let raw = b"From: a@example.org\r\nSubject: Con adjuntos\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=M\r\n\r\n\
--M\r\nContent-Type: multipart/related; boundary=R\r\n\r\n\
--R\r\nContent-Type: text/html\r\n\r\n<p>Logo: <img src=\"cid:logo1\"></p>\r\n\
--R\r\nContent-Type: image/png\r\nContent-ID: <logo1>\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n\
--R--\r\n\
--M\r\nContent-Type: application/pdf; name=\"factura.pdf\"\r\nContent-Disposition: attachment; filename=\"factura.pdf\"\r\n\
Content-ID: <otro>\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQ=\r\n\
--M--\r\n";
        let m = parse_message(1, Flags::default(), 0, None, raw);
        assert_eq!(m.attachments.len(), 2, "{:?}", m.attachments);
        let logo = m.attachments.iter().find(|a| a.content_type == "image/png").unwrap();
        assert_eq!(logo.content_id.as_deref(), Some("logo1"));
        assert_eq!(&logo.data[..4], b"\x89PNG");
        let pdf = m.attachments.iter().find(|a| a.content_type == "application/pdf").unwrap();
        assert_eq!(pdf.filename.as_deref(), Some("factura.pdf"));
        assert_eq!(pdf.content_id, None, "not used in the HTML");
        assert_eq!(&pdf.data, b"%PDF-1.4");
    }

    #[test]
    fn html_only_gets_text_version() {
        let raw = b"From: a@example.org\r\nSubject: x\r\nContent-Type: text/html\r\n\r\n<p>Hola <b>mundo</b></p>\r\n";
        let m = parse_message(1, Flags::default(), 10, None, raw);
        assert!(m.body_html.unwrap().contains("<b>mundo</b>"));
        assert!(m.body_text.unwrap().contains("Hola mundo"));
    }
}

/// Is it an automatic or list message? (It is not auto-replied to.) Looks at Auto-Submitted,
/// Precedence, List-Id, X-Autoreply and an empty Return-Path. PGP/MIME and S/MIME signatures
/// and wrappers: not shown as attachments.
fn is_crypto_part(content_type: &str) -> bool {
    matches!(
        content_type,
        "application/pgp-signature"
            | "application/pgp-encrypted"
            | "application/pkcs7-signature"
            | "application/x-pkcs7-signature"
            | "application/pkcs7-mime"
            | "application/x-pkcs7-mime"
    )
}

/// Raw value of a header (as is, with its line folding), if the message has it.
pub fn header(raw: &[u8], name: &str) -> Option<String> {
    let msg = MessageParser::default().parse_headers(raw)?;
    msg.header_raw(name).map(|v| v.trim().to_string())
}

pub fn is_automated(raw: &[u8]) -> bool {
    let Some(msg) = MessageParser::default().parse_headers(raw) else { return true };
    let text = |name: &str| msg.header_raw(name).map(|v| v.trim().to_ascii_lowercase());
    if text("Auto-Submitted").is_some_and(|v| v != "no") {
        return true;
    }
    if text("Precedence").is_some_and(|v| matches!(v.as_str(), "bulk" | "list" | "junk")) {
        return true;
    }
    // Delivery reports and read receipts.
    if text("Content-Type").is_some_and(|v| v.starts_with("multipart/report")) {
        return true;
    }
    if text("List-Id").is_some() || text("List-Unsubscribe").is_some() {
        return true;
    }
    if text("X-Autoreply").is_some() || text("X-Autorespond").is_some() {
        return true;
    }
    text("Return-Path").is_some_and(|v| v == "<>")
}

#[cfg(test)]
mod automated_tests {
    use super::is_automated;

    #[test]
    fn detects_lists_and_auto_replies() {
        let personal = b"From: a@example.com\r\nSubject: Hola\r\n\r\nx";
        assert!(!is_automated(personal));
        for h in [
            "Auto-Submitted: auto-replied",
            "Precedence: bulk",
            "Content-Type: multipart/report; report-type=disposition-notification; boundary=x",
            "List-Id: <lista.example.com>",
            "List-Unsubscribe: <mailto:baja@example.com>",
            "Return-Path: <>",
        ] {
            let raw = format!("From: a@example.com\r\n{h}\r\nSubject: x\r\n\r\nx");
            assert!(is_automated(raw.as_bytes()), "{h}");
        }
        let no = b"From: a@example.com\r\nAuto-Submitted: no\r\n\r\nx";
        assert!(!is_automated(no));
    }
}
