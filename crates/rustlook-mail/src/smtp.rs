// SPDX-License-Identifier: GPL-3.0-or-later
//! Envío por SMTP (TLS implícito o STARTTLS, nunca en claro).

use crate::{Error, Result};
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use rustlook_core::{Address, OutgoingMessage, Security, ServerConfig};

fn mailbox(a: &Address) -> Result<Mailbox> {
    let email = a.email.parse().map_err(|e| Error::Build(format!("{}: {e}", a.email)))?;
    Ok(Mailbox::new(a.name.clone(), email))
}

/// Construye el mensaje RFC 5322. Devuelve el mensaje listo para enviar.
pub fn build(from: &Address, m: &OutgoingMessage) -> Result<Message> {
    let mut b = Message::builder().from(mailbox(from)?).subject(m.subject.clone());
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
    let domain = from.email.rsplit_once('@').map(|x| x.1).unwrap_or("rustlook.invalid");
    b = b.message_id(Some(format!("<{}@{domain}>", unique_id())));
    if m.attachments.is_empty() {
        return b
            .header(ContentType::TEXT_PLAIN)
            .body(m.body_text.clone())
            .map_err(|e| Error::Build(e.to_string()));
    }
    let mut mixed = MultiPart::mixed().singlepart(SinglePart::plain(m.body_text.clone()));
    for a in &m.attachments {
        let ct = ContentType::parse(&a.content_type)
            .unwrap_or_else(|_| ContentType::parse("application/octet-stream").unwrap());
        let name = a.filename.clone().unwrap_or_else(|| "adjunto".into());
        mixed = mixed.singlepart(Attachment::new(name).body(a.data.clone(), ct));
    }
    b.multipart(mixed).map_err(|e| Error::Build(e.to_string()))
}

/// Envía el mensaje. `tls` permite cambiar la verificación (solo para tests).
pub async fn send(
    server: &ServerConfig,
    password: &str,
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
    let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&server.host)
        .port(server.port)
        .tls(tls)
        .credentials(Credentials::new(server.username.clone(), password.to_string()))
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

/// Parámetros TLS que aceptan cualquier certificado. Solo para servidores de prueba.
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
    use super::*;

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
        assert!(!raw.contains("oculto@example.org"), "BCC no debe ir en las cabeceras");
        let parsed = crate::parse::parse_message(1, Default::default(), 0, None, raw.as_bytes());
        assert_eq!(parsed.subject, "Re: Reunión");
        assert_eq!(parsed.to[0].name.as_deref(), Some("José Pérez"));
    }
}
