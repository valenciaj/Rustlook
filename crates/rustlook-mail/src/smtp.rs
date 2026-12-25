// SPDX-License-Identifier: GPL-3.0-or-later
//! Sending over SMTP (implicit TLS or STARTTLS, never in the clear).

use crate::secure::{self, Part, SecureKeys};
use crate::{Credential, Error, Result};
pub use lettre::Message;
use lettre::message::{
    Attachment, Mailbox, MultiPart, SinglePart,
    header::{ContentTransferEncoding, ContentType},
};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use rustlook_core::{Address, OutgoingMessage, Security, ServerConfig};

pub(crate) fn mailbox(a: &Address) -> Result<Mailbox> {
    let email = a.email.parse().map_err(|e| Error::Build(format!("{}: {e}", a.email)))?;
    Ok(Mailbox::new(a.name.clone(), email))
}

/// Builds the RFC 5322 message. Returns the message ready to send.
pub fn build(from: &Address, m: &OutgoingMessage) -> Result<Message> {
    build_with(from, m, None, false, false, None)
}

/// Like [`build`], but signs or encrypts according to `m.security` with the given keys.
pub fn build_secure(from: &Address, m: &OutgoingMessage, keys: &SecureKeys) -> Result<Message> {
    build_with(from, m, None, false, false, Some(keys))
}

/// Auto-reply: carries `Auto-Submitted: auto-replied` (RFC 3834) so other systems do not
/// reply in turn.
pub fn build_auto_reply(from: &Address, m: &OutgoingMessage) -> Result<Message> {
    build_with(from, m, None, false, true, None)
}

#[derive(Clone)]
struct AutoSubmitted;

impl lettre::message::header::Header for AutoSubmitted {
    fn name() -> lettre::message::header::HeaderName {
        lettre::message::header::HeaderName::new_from_ascii_str("Auto-Submitted")
    }
    fn parse(_: &str) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(AutoSubmitted)
    }
    fn display(&self) -> lettre::message::header::HeaderValue {
        lettre::message::header::HeaderValue::new(Self::name(), "auto-replied".into())
    }
}

/// `User-Agent: Rustlook/<version>`, as Thunderbird does: tells which program wrote the message.
#[derive(Clone)]
struct UserAgent;

impl lettre::message::header::Header for UserAgent {
    fn name() -> lettre::message::header::HeaderName {
        lettre::message::header::HeaderName::new_from_ascii_str("User-Agent")
    }
    fn parse(_: &str) -> std::result::Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(UserAgent)
    }
    fn display(&self) -> lettre::message::header::HeaderValue {
        let value = concat!("Rustlook/", env!("CARGO_PKG_VERSION"));
        lettre::message::header::HeaderValue::new(Self::name(), value.into())
    }
}

/// Adds the `User-Agent` header to a built message. It goes in the outer headers, which no
/// signature covers, so it also works on signed and encrypted messages.
pub fn add_user_agent(message: &mut Message) {
    message.headers_mut().set(UserAgent);
}

/// Builds a draft: keeps the Bcc, allows having no recipients and uses `message_id` so it can
/// be found and replaced when saved again.
pub fn build_draft(from: &Address, m: &OutgoingMessage, message_id: &str) -> Result<Message> {
    build_with(from, m, Some(message_id.to_string()), true, false, None)
}

/// Generates a new Message-ID for the sender's domain.
pub fn new_message_id(from: &Address) -> String {
    let domain = from.email.rsplit_once('@').map(|x| x.1).unwrap_or("rustlook.invalid");
    format!("<{}@{domain}>", unique_id())
}

fn build_with(
    from: &Address,
    m: &OutgoingMessage,
    message_id: Option<String>,
    draft: bool,
    auto_reply: bool,
    keys: Option<&SecureKeys>,
) -> Result<Message> {
    let mut b = Message::builder().from(mailbox(from)?).subject(m.subject.clone());
    if auto_reply {
        b = b.header(AutoSubmitted);
    }
    if draft {
        let addr: lettre::Address =
            from.email.parse().map_err(|e| Error::Build(format!("{}: {e}", from.email)))?;
        let env = lettre::address::Envelope::new(Some(addr.clone()), vec![addr])
            .map_err(|e| Error::Build(e.to_string()))?;
        b = b.envelope(env).keep_bcc();
    }
    for a in &m.to {
        b = b.to(mailbox(a)?);
    }
    for a in &m.cc {
        b = b.cc(mailbox(a)?);
    }
    for a in &m.bcc {
        b = b.bcc(mailbox(a)?);
    }
    if let Some(id) = &m.in_reply_to {
        b = b.in_reply_to(id.clone());
    }
    for r in &m.references {
        b = b.references(r.clone());
    }
    b = b.message_id(Some(message_id.unwrap_or_else(|| new_message_id(from))));
    let secure = keys.filter(|_| !m.security.is_plain());
    let text = if secure.is_some() {
        // Text in quoted-printable: no server touches it and the signature stays valid.
        SinglePart::builder()
            .header(ContentType::TEXT_PLAIN)
            .header(ContentTransferEncoding::QuotedPrintable)
            .body(m.body_text.clone())
    } else {
        SinglePart::plain(m.body_text.clone())
    };
    let inner = if m.attachments.is_empty() {
        if secure.is_none() {
            return b
                .header(ContentType::TEXT_PLAIN)
                .body(m.body_text.clone())
                .map_err(|e| Error::Build(e.to_string()));
        }
        Part::Single(text)
    } else {
        let mut mixed = MultiPart::mixed().singlepart(text);
        for a in &m.attachments {
            let ct = ContentType::parse(&a.content_type)
                .unwrap_or_else(|_| ContentType::parse("application/octet-stream").unwrap());
            let name = a.filename.clone().unwrap_or_else(|| "adjunto".into());
            mixed = mixed.singlepart(Attachment::new(name).body(a.data.clone(), ct));
        }
        Part::Multi(mixed)
    };
    let part = match secure {
        Some(keys) => secure::protect(inner, &m.security, keys)?,
        None => inner,
    };
    match part {
        Part::Single(p) => b.singlepart(p),
        Part::Multi(p) => b.multipart(p),
    }
    .map_err(|e| Error::Build(e.to_string()))
}

/// Sends the message. `tls` allows changing the verification (tests only).
pub async fn send(
    server: &ServerConfig,
    credential: &Credential,
    message: &Message,
    tls: Option<TlsParameters>,
) -> Result<()> {
    let params = match tls {
        Some(p) => p,
        None => TlsParameters::new(server.host.clone()).map_err(|e| Error::Smtp(e.to_string()))?,
    };
    let tls = match server.security {
        Security::Tls => Tls::Wrapper(params),
        Security::Starttls => Tls::Required(params),
    };
    let (secret, mechanisms) = match credential {
        Credential::Password(pw) => (pw, vec![Mechanism::Plain, Mechanism::Login]),
        Credential::OAuth2(token) => (token, vec![Mechanism::Xoauth2]),
    };
    let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&server.host)
        .port(server.port)
        .tls(tls)
        .credentials(Credentials::new(server.username.clone(), secret.to_string()))
        .authentication(mechanisms)
        .timeout(Some(std::time::Duration::from_secs(60)))
        .build();
    transport.send(message.clone()).await.map_err(|e| {
        if e.status().is_some_and(|c| c.to_string() == "535") {
            Error::Auth
        } else {
            Error::Smtp(e.to_string())
        }
    })?;
    Ok(())
}

/// TLS parameters that accept any certificate. Only for test servers.
pub fn insecure_tls_for_tests(host: &str) -> Result<TlsParameters> {
    TlsParameters::builder(host.to_string())
        .dangerous_accept_invalid_certs(true)
        .dangerous_accept_invalid_hostnames(true)
        .build()
        .map_err(|e| Error::Smtp(e.to_string()))
}

fn unique_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{nanos:x}.{n}.{}.rustlook", std::process::id())
}

#[cfg(test)]
mod tests {

    #[test]
    fn auto_reply_has_auto_submitted_header() {
        let from = Address { name: None, email: "ana@example.com".into() };
        let m = OutgoingMessage {
            to: vec![Address { name: None, email: "luis@example.com".into() }],
            subject: "Fuera de la oficina".into(),
            body_text: "Vuelvo el lunes.".into(),
            ..Default::default()
        };
        let raw = String::from_utf8(build_auto_reply(&from, &m).unwrap().formatted()).unwrap();
        assert!(raw.contains("Auto-Submitted: auto-replied"), "{raw}");
        let normal = String::from_utf8(build(&from, &m).unwrap().formatted()).unwrap();
        assert!(!normal.contains("Auto-Submitted"));
    }

    use super::*;

    #[test]
    fn user_agent_only_when_added() {
        let from = Address { name: None, email: "ana@example.com".into() };
        let m = OutgoingMessage {
            to: vec![Address { name: None, email: "luis@example.com".into() }],
            subject: "Hola".into(),
            body_text: "Hola.".into(),
            ..Default::default()
        };
        let mut message = build(&from, &m).unwrap();
        assert!(!String::from_utf8(message.formatted()).unwrap().contains("User-Agent"));
        add_user_agent(&mut message);
        let raw = String::from_utf8(message.formatted()).unwrap();
        let line = concat!("User-Agent: Rustlook/", env!("CARGO_PKG_VERSION"));
        assert!(raw.split("\r\n\r\n").next().unwrap().contains(line), "{raw}");
    }

    #[test]
    fn builds_with_attachments_roundtrip() {
        let from = Address { name: None, email: "ana@example.com".into() };
        let m = OutgoingMessage {
            to: vec![Address { name: None, email: "b@example.org".into() }],
            subject: "Factura".into(),
            body_text: "Adjunto la factura.".into(),
            attachments: vec![rustlook_core::AttachmentData {
                filename: Some("factura ñ.pdf".into()),
                content_type: "application/pdf".into(),
                content_id: None,
                data: b"%PDF-1.4 datos".to_vec(),
            }],
            ..Default::default()
        };
        let raw = build(&from, &m).unwrap().formatted();
        let p = crate::parse::parse_message(1, Default::default(), 0, None, &raw);
        assert!(p.body_text.unwrap().contains("Adjunto la factura."));
        assert_eq!(p.attachments.len(), 1);
        assert_eq!(p.attachments[0].filename.as_deref(), Some("factura ñ.pdf"));
        assert_eq!(p.attachments[0].content_type, "application/pdf");
        assert_eq!(p.attachments[0].data, b"%PDF-1.4 datos");
    }

    #[test]
    fn draft_without_recipients_keeps_bcc_and_id() {
        let from = Address { name: None, email: "ana@example.com".into() };
        let empty = OutgoingMessage {
            subject: "Idea".into(),
            body_text: "...".into(),
            ..Default::default()
        };
        let raw =
            String::from_utf8(build_draft(&from, &empty, "<d1@example.com>").unwrap().formatted())
                .unwrap();
        assert!(raw.contains("Message-ID: <d1@example.com>"));
        let with_bcc = OutgoingMessage {
            bcc: vec![Address { name: None, email: "oculto@example.org".into() }],
            ..empty
        };
        let raw = String::from_utf8(
            build_draft(&from, &with_bcc, "<d1@example.com>").unwrap().formatted(),
        )
        .unwrap();
        assert!(raw.contains("Bcc: oculto@example.org"));
        let p = crate::parse::parse_message(1, Default::default(), 0, None, raw.as_bytes());
        assert_eq!(p.message_id.as_deref(), Some("<d1@example.com>"));
    }

    #[test]
    fn builds_reply_with_headers() {
        let from = Address { name: Some("Ana".into()), email: "ana@example.com".into() };
        let m = OutgoingMessage {
            to: vec![Address {
                name: Some("José Pérez".into()), email: "jose@example.org".into()
            }],
            bcc: vec![Address { name: None, email: "oculto@example.org".into() }],
            subject: "Re: Reunión".into(),
            body_text: "Vale, nos vemos.".into(),
            in_reply_to: Some("<abc@example.org>".into()),
            references: vec!["<abc@example.org>".into()],
            ..Default::default()
        };
        let raw = String::from_utf8(build(&from, &m).unwrap().formatted()).unwrap();
        assert!(raw.contains("In-Reply-To: <abc@example.org>"));
        assert!(raw.contains("References: <abc@example.org>"));
        assert!(raw.contains("Message-ID: <"));
        assert!(raw.contains("@example.com>"));
        assert!(!raw.contains("oculto@example.org"), "Bcc must not be in the headers");
        let parsed = crate::parse::parse_message(1, Default::default(), 0, None, raw.as_bytes());
        assert_eq!(parsed.subject, "Re: Reunión");
        assert_eq!(parsed.to[0].name.as_deref(), Some("José Pérez"));
    }
}
