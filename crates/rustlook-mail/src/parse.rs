// SPDX-License-Identifier: GPL-3.0-or-later
//! Conversión de un mensaje RFC 5322 en bruto a [`NewMessage`].

use chrono::{DateTime, TimeZone, Utc};
use mail_parser::MessageParser;
use rustlook_core::{Address, Flags, NewMessage};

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
        };
    };

    let addrs = |a: Option<&mail_parser::Address>| -> Vec<Address> {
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
    };

    let date = msg
        .date()
        .and_then(|d| Utc.timestamp_opt(d.to_timestamp(), 0).single())
        .or(internal_date)
        .unwrap_or_else(Utc::now);

    let has_html = msg.html_bodies().any(|p| p.is_text_html());
    let body_html = if has_html { msg.body_html(0).map(|s| s.into_owned()) } else { None };
    // body_text convierte HTML a texto si no hay parte de texto: así la búsqueda funciona igual.
    let body_text = msg.body_text(0).map(|s| s.into_owned());

    NewMessage {
        uid,
        message_id: msg.message_id().map(|s| format!("<{s}>")),
        in_reply_to: msg.in_reply_to().as_text().map(|s| format!("<{s}>")),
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
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Hola, nos vemos ma\xc3\xb1ana.\r\n";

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
        assert_eq!(m.date.to_rfc3339(), "2026-12-15T09:30:00+00:00");
        assert!(m.body_text.unwrap().contains("mañana"));
        assert!(m.body_html.is_none());
    }

    #[test]
    fn html_only_gets_text_version() {
        let raw = b"From: a@example.org\r\nSubject: x\r\nContent-Type: text/html\r\n\r\n<p>Hola <b>mundo</b></p>\r\n";
        let m = parse_message(1, Flags::default(), 10, None, raw);
        assert!(m.body_html.unwrap().contains("<b>mundo</b>"));
        assert!(m.body_text.unwrap().contains("Hola mundo"));
    }
}
