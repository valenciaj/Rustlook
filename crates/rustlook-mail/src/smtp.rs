// SPDX-License-Identifier: GPL-3.0-or-later
//! Sending over SMTP (implicit TLS or STARTTLS, never in the clear).

use crate::secure::{self, Part, SecureKeys};
use crate::{Credential, Error, Result};
pub use lettre::Message;
use lettre::address::Envelope;
use lettre::message::{
    Attachment, Mailbox, MultiPart, SinglePart,
    header::{ContentTransferEncoding, ContentType},
};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use rustlook_core::rich::RichText;
use rustlook_core::{Address, AttachmentData, OutgoingMessage, Security, ServerConfig};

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
    if m.request_receipt {
        b = b.header(crate::receipt::Request(from.email.clone()));
    }
    if draft {
        let addr: lettre::Address =
            from.email.parse().map_err(|e| Error::Build(format!("{}: {e}", from.email)))?;
        let env = Envelope::new(Some(addr.clone()), vec![addr])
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
    // In quoted-printable when protected: no server touches it and the signature stays valid.
    let text_part = |ct: ContentType, body: String| {
        let b = SinglePart::builder().header(ct);
        if secure.is_some() {
            b.header(ContentTransferEncoding::QuotedPrintable).body(body)
        } else {
            b.body(body)
        }
    };
    let html = m.body_html.as_deref().filter(|h| !h.trim().is_empty());
    let (images, files): (Vec<_>, Vec<_>) =
        m.attachments.iter().partition(|a| embedded_id(a, html).is_some());
    let plain = match html {
        Some(h) if m.body_text.trim().is_empty() => RichText::from_html(h).to_plain(),
        _ => m.body_text.clone(),
    };
    let body = match html {
        None => Part::Single(text_part(ContentType::TEXT_PLAIN, plain)),
        Some(h) => {
            let both =
                MultiPart::alternative().singlepart(text_part(ContentType::TEXT_PLAIN, plain));
            let h = text_part(ContentType::TEXT_HTML, h.to_string());
            Part::Multi(if images.is_empty() {
                both.singlepart(h)
            } else {
                let mut related = MultiPart::related().singlepart(h);
                for a in images {
                    let id = a.content_id.clone().unwrap_or_default();
                    let image = match &a.filename {
                        Some(name) => Attachment::new_inline_with_name(id, name.clone()),
                        None => Attachment::new_inline(id),
                    };
                    related = related.singlepart(image.body(a.data.clone(), content_type(a)));
                }
                both.multipart(related)
            })
        }
    };
    let inner = if files.is_empty() {
        body
    } else {
        let mut mixed = match body {
            Part::Single(p) => MultiPart::mixed().singlepart(p),
            Part::Multi(p) => MultiPart::mixed().multipart(p),
        };
        for a in files {
            let name = a.filename.clone().unwrap_or_else(|| "adjunto".into());
            mixed = mixed.singlepart(Attachment::new(name).body(a.data.clone(), content_type(a)));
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

/// Content-ID of an attachment that the HTML shows as an embedded image.
fn embedded_id<'a>(a: &'a AttachmentData, html: Option<&str>) -> Option<&'a str> {
    let id = a.content_id.as_deref().filter(|id| !id.is_empty())?;
    html?.contains(&format!("cid:{id}")).then_some(id)
}

fn content_type(a: &AttachmentData) -> ContentType {
    ContentType::parse(&a.content_type)
        .unwrap_or_else(|_| ContentType::parse("application/octet-stream").unwrap())
}

/// Sends the message. `tls` allows changing the verification (tests only).
pub async fn send(
    server: &ServerConfig,
    credential: &Credential,
    message: &Message,
    tls: Option<TlsParameters>,
) -> Result<()> {
    let transport = transport(server, credential, tls)?;
    transport.send(message.clone()).await.map_err(smtp_error)?;
    Ok(())
}

/// Sends a read receipt. RFC 8098 wants its envelope without a sender, so that nothing is ever
/// sent back; to the servers that refuse that, it goes with the one of the message.
pub async fn send_receipt(
    server: &ServerConfig,
    credential: &Credential,
    message: &Message,
    tls: Option<TlsParameters>,
) -> Result<()> {
    let transport = transport(server, credential, tls)?;
    let empty = Envelope::new(None, message.envelope().to().to_vec())
        .map_err(|e| Error::Build(e.to_string()))?;
    let raw = message.formatted();
    match transport.send_raw(&empty, &raw).await.map_err(|e| (e.status().is_some(), smtp_error(e)))
    {
        Ok(_) => return Ok(()),
        // Only if the server answered no: otherwise it could arrive twice.
        Err((true, Error::Smtp(e))) => {
            tracing::debug!(error = %e, "receipt without a sender refused")
        }
        Err((_, e)) => return Err(e),
    }
    transport.send_raw(message.envelope(), &raw).await.map_err(smtp_error)?;
    Ok(())
}

fn smtp_error(e: lettre::transport::smtp::Error) -> Error {
    if e.status().is_some_and(|c| c.to_string() == "535") {
        Error::Auth
    } else {
        Error::Smtp(e.to_string())
    }
}

fn transport(
    server: &ServerConfig,
    credential: &Credential,
    tls: Option<TlsParameters>,
) -> Result<AsyncSmtpTransport<Tokio1Executor>> {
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
    Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&server.host)
        .port(server.port)
        .tls(tls)
        .credentials(Credentials::new(server.username.clone(), secret.to_string()))
        .authentication(mechanisms)
        .timeout(Some(std::time::Duration::from_secs(60)))
        .build())
}

/// TLS parameters that accept any certificate. Only for test servers.
pub fn insecure_tls_for_tests(host: &str) -> Result<TlsParameters> {
    TlsParameters::builder(host.to_string())
        .dangerous_accept_invalid_certs(true)
        .dangerous_accept_invalid_hostnames(true)
        .build()
        .map_err(|e| Error::Smtp(e.to_string()))
}

pub(crate) fn unique_id() -> String {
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
    fn html_with_embedded_image_and_file() {
        let from = Address { name: None, email: "ana@example.com".into() };
        let file = |name: &str, ct: &str, id: Option<&str>| AttachmentData {
            filename: Some(name.into()),
            content_type: ct.into(),
            content_id: id.map(str::to_string),
            data: name.as_bytes().to_vec(),
        };
        let mut m = OutgoingMessage {
            subject: "Foto".into(),
            body_text: "Mira [playa.png]".into(),
            body_html: Some("<b>Mira</b> <img src=\"cid:i1@example.com\">".into()),
            attachments: vec![
                file("playa.png", "image/png", Some("i1@example.com")),
                file("suelto.png", "image/png", Some("otro@example.com")),
                file("notas.pdf", "application/pdf", None),
            ],
            ..Default::default()
        };
        let raw = build_draft(&from, &m, "<d@example.com>").unwrap().formatted();
        let p = crate::parse::parse_message(1, Default::default(), 0, None, &raw);
        assert_eq!(p.body_text.as_deref().map(str::trim), Some("Mira [playa.png]"));
        assert_eq!(p.body_html.as_deref().map(str::trim), m.body_html.as_deref());
        let found: Vec<_> = p
            .attachments
            .iter()
            .map(|a| (a.filename.as_deref().unwrap(), a.content_id.as_deref()))
            .collect();
        let expected =
            [("playa.png", Some("i1@example.com")), ("suelto.png", None), ("notas.pdf", None)];
        assert_eq!(found, expected);
        assert_eq!(p.attachments[0].data, b"playa.png");

        // Without a text version, it is made from the HTML.
        m.body_text.clear();
        m.attachments.clear();
        let raw = build_draft(&from, &m, "<d@example.com>").unwrap().formatted();
        let raw = String::from_utf8(raw).unwrap();
        assert!(raw.contains("multipart/alternative") && !raw.contains("multipart/mixed"), "{raw}");
        let p = crate::parse::parse_message(1, Default::default(), 0, None, raw.as_bytes());
        assert_eq!(p.body_text.as_deref().map(str::trim), Some("Mira [image]"));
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
    fn asks_for_a_receipt_also_in_drafts() {
        let from = Address { name: Some("Ana Pérez".into()), email: "ana@example.com".into() };
        let mut m = OutgoingMessage { to: vec![from.clone()], ..Default::default() };
        assert!(!crate::receipt::is_requested(&build(&from, &m).unwrap().formatted()));
        m.request_receipt = true;
        for message in [build(&from, &m), build_draft(&from, &m, "<d@example.com>")] {
            let raw = message.unwrap().formatted();
            assert!(crate::receipt::is_requested(&raw));
            assert_eq!(crate::receipt::requested_by(&raw)[0].email, "ana@example.com");
        }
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
