// SPDX-License-Identifier: GPL-3.0-or-later
//! Signed and encrypted messages: PGP/MIME (RFC 3156) and S/MIME (RFC 8551).
//!
//! When sending, the inner part (text and attachments) is built and wrapped in
//! `multipart/signed`, `multipart/encrypted` or `application/pkcs7-mime`.
//! When receiving, the wrapper is undone and the inner part is returned to be
//! read like a normal message.

use crate::{Error, Result};
use lettre::message::header::{ContentDisposition, ContentTransferEncoding, ContentType};
use lettre::message::{MultiPart, SinglePart};
use rustlook_core::{CryptoMethod, SecurityRequest};
use rustlook_crypto::{Verification, pgp, smime};
use rustlook_i18n::tr;

/// Who signs.
pub enum Signer<'a> {
    Pgp { secret: &'a str, passphrase: &'a str },
    Smime(&'a smime::Identity),
}

/// Keys to send a protected message.
#[derive(Default)]
pub struct SecureKeys<'a> {
    pub signer: Option<Signer<'a>>,
    /// OpenPGP public keys (armor) or PEM certificates of all the recipients and of the sender,
    /// so the sent message can be read later.
    pub recipients: Vec<String>,
}

/// lettre MIME part: single or multipart.
pub enum Part {
    Single(SinglePart),
    Multi(MultiPart),
}

impl Part {
    fn formatted(&self) -> Vec<u8> {
        match self {
            Part::Single(p) => p.formatted(),
            Part::Multi(p) => p.formatted(),
        }
    }
}

fn ct(s: &str) -> ContentType {
    ContentType::parse(s).expect("valid content type")
}

fn crypto_err(e: rustlook_crypto::Error) -> Error {
    Error::Build(e.to_string())
}

/// What gets signed: the part exactly as it goes in the message, without the final line
/// break, which belongs to the boundary (RFC 1847).
fn signed_bytes(part: &Part) -> Vec<u8> {
    let mut v = part.formatted();
    if v.ends_with(b"\r\n") {
        v.truncate(v.len() - 2);
    }
    v
}

fn add(b: lettre::message::MultiPartBuilder, part: Part) -> MultiPart {
    match part {
        Part::Single(p) => b.singlepart(p),
        Part::Multi(p) => b.multipart(p),
    }
}

/// Wraps `inner` according to `req`.
pub fn protect(inner: Part, req: &SecurityRequest, keys: &SecureKeys) -> Result<Part> {
    if req.is_plain() {
        return Ok(inner);
    }
    if req.encrypt && keys.recipients.is_empty() {
        return Err(Error::Build(tr("there are no recipient keys to encrypt with").into()));
    }
    let signer = match (req.sign, &keys.signer) {
        (false, _) => None,
        (true, Some(s)) => Some(s),
        (true, None) => return Err(Error::Build(tr("there is no own key to sign with").into())),
    };
    match req.method {
        CryptoMethod::Pgp => {
            let pgp_signer = match signer {
                Some(Signer::Pgp { secret, passphrase }) => Some((*secret, *passphrase)),
                Some(Signer::Smime(_)) => {
                    return Err(Error::Build(tr("the signing key is not OpenPGP").into()));
                }
                None => None,
            };
            if req.encrypt {
                let data = inner.formatted();
                let armored =
                    pgp::encrypt(&keys.recipients, pgp_signer, &data).map_err(crypto_err)?;
                Ok(Part::Multi(pgp_encrypted(armored)))
            } else {
                let (secret, pass) = pgp_signer.expect("signature requested");
                let sig =
                    pgp::sign_detached(secret, pass, &signed_bytes(&inner)).map_err(crypto_err)?;
                let sig_part = SinglePart::builder()
                    .header(ct("application/pgp-signature; name=\"signature.asc\""))
                    .header(ContentDisposition::attachment("signature.asc"))
                    .header(ContentTransferEncoding::SevenBit)
                    .body(sig);
                let b = MultiPart::signed("application/pgp-signature".into(), "pgp-sha256".into());
                Ok(Part::Multi(add(b, inner).singlepart(sig_part)))
            }
        }
        CryptoMethod::Smime => {
            let id = match signer {
                Some(Signer::Smime(id)) => Some(*id),
                Some(Signer::Pgp { .. }) => {
                    return Err(Error::Build(tr("the signing key is not S/MIME").into()));
                }
                None => None,
            };
            let content = match id {
                Some(id) => {
                    let sig =
                        smime::sign_detached(id, &signed_bytes(&inner)).map_err(crypto_err)?;
                    let sig_part = SinglePart::builder()
                        .header(ct("application/pkcs7-signature; name=\"smime.p7s\""))
                        .header(ContentDisposition::attachment("smime.p7s"))
                        .header(ContentTransferEncoding::Base64)
                        .body(sig);
                    let b =
                        MultiPart::signed("application/pkcs7-signature".into(), "sha-256".into());
                    Part::Multi(add(b, inner).singlepart(sig_part))
                }
                None => inner,
            };
            if !req.encrypt {
                return Ok(content);
            }
            let der = smime::encrypt(&keys.recipients, &content.formatted()).map_err(crypto_err)?;
            Ok(Part::Single(
                SinglePart::builder()
                    .header(ct(
                        "application/pkcs7-mime; smime-type=enveloped-data; name=\"smime.p7m\"",
                    ))
                    .header(ContentDisposition::attachment("smime.p7m"))
                    .header(ContentTransferEncoding::Base64)
                    .body(der),
            ))
        }
    }
}

fn pgp_encrypted(armored: String) -> MultiPart {
    MultiPart::encrypted("application/pgp-encrypted".into())
        .singlepart(
            SinglePart::builder()
                .header(ct("application/pgp-encrypted"))
                .header(ContentTransferEncoding::SevenBit)
                .body(String::from("Version: 1\r\n")),
        )
        .singlepart(
            SinglePart::builder()
                .header(ct("application/octet-stream; name=\"encrypted.asc\""))
                .header(ContentDisposition::inline_with_name("encrypted.asc"))
                .header(ContentTransferEncoding::SevenBit)
                .body(armored),
        )
}

// ---------------------------------------------------------------------------
// Receiving

/// How a message arrived protected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Protection {
    pub method: CryptoMethod,
    pub encrypted: bool,
    /// `None` if it was not signed.
    pub signature: Option<Verification>,
}

/// Keys to read protected messages.
#[derive(Default)]
pub struct ReadKeys {
    /// Own OpenPGP secret keys, with their passphrase.
    pub pgp_secrets: Vec<(String, String)>,
    /// Known OpenPGP public keys (contacts and own).
    pub pgp_known: Vec<String>,
    /// Own S/MIME identities.
    pub smime: Vec<smime::Identity>,
}

/// Result of opening a protected message.
#[derive(Debug, Clone)]
pub struct Opened {
    /// Headers of the original message with the inner part as the body: it can be parsed like a
    /// normal message.
    pub raw: Vec<u8>,
    pub protection: Protection,
    /// The signer's S/MIME certificate, to store it and be able to encrypt to them.
    pub signer_cert: Option<String>,
}

/// What kind of protection the message has, without opening it.
pub fn detect(raw: &[u8]) -> Option<(CryptoMethod, bool)> {
    let (headers, _) = split(raw)?;
    let ctype = header_value(headers, "content-type")?.to_ascii_lowercase();
    let protocol = param(&ctype, "protocol").unwrap_or_default();
    if ctype.starts_with("multipart/encrypted") && protocol == "application/pgp-encrypted" {
        Some((CryptoMethod::Pgp, true))
    } else if ctype.starts_with("multipart/signed") && protocol == "application/pgp-signature" {
        Some((CryptoMethod::Pgp, false))
    } else if ctype.starts_with("multipart/signed")
        && (protocol == "application/pkcs7-signature"
            || protocol == "application/x-pkcs7-signature")
    {
        Some((CryptoMethod::Smime, false))
    } else if ctype.starts_with("application/pkcs7-mime")
        || ctype.starts_with("application/x-pkcs7-mime")
    {
        // Opaque `signed-data` (rarely used) is shown as is.
        let signed_only = param(&ctype, "smime-type").is_some_and(|t| t == "signed-data");
        (!signed_only).then_some((CryptoMethod::Smime, true))
    } else {
        None
    }
}

/// Opens a protected message: decrypts and checks the signature. `None` if it is not protected.
pub fn open(raw: &[u8], keys: &ReadKeys) -> Option<Result<Opened>> {
    let (method, _) = detect(raw)?;
    Some(open_inner(raw, method, keys))
}

fn open_inner(raw: &[u8], method: CryptoMethod, keys: &ReadKeys) -> Result<Opened> {
    let (headers, body) = split(raw).ok_or_else(|| Error::Build(tr("malformed message").into()))?;
    let top_ct = header_value(headers, "content-type").unwrap_or_default();
    let mut protection = Protection { method, encrypted: false, signature: None };
    let mut signer_cert = None;
    let lower = top_ct.to_ascii_lowercase();

    // 1) Decrypt if needed: the result is a MIME entity.
    let entity: Vec<u8> = if lower.starts_with("multipart/encrypted") {
        let boundary = param(&top_ct, "boundary").ok_or_else(|| bad(tr("no boundary")))?;
        let parts = multipart_parts(body, &boundary);
        let armored = parts
            .get(1)
            .and_then(|p| split(p))
            .map(|(_, b)| String::from_utf8_lossy(b).into_owned())
            .ok_or_else(|| bad(tr("the encrypted part is missing")))?;
        let mut last = None;
        let mut done = None;
        for (secret, pass) in &keys.pgp_secrets {
            match pgp::decrypt(secret, pass, &keys.pgp_known, &armored) {
                Ok(d) => {
                    done = Some(d);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        let d = done.ok_or_else(|| match last {
            Some(e) => Error::Build(e.to_string()),
            None => bad(tr("there is no own OpenPGP key to decrypt with")),
        })?;
        protection.encrypted = true;
        protection.signature = d.signature;
        d.data
    } else if (lower.starts_with("application/pkcs7-mime")
        || lower.starts_with("application/x-pkcs7-mime"))
        && !param(&lower, "smime-type").is_some_and(|t| t == "signed-data")
    {
        let der = decode_body(headers, body);
        let mut last = None;
        let mut done = None;
        for id in &keys.smime {
            match smime::decrypt(id, &der) {
                Ok(d) => {
                    done = Some(d);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        protection.encrypted = true;
        done.ok_or_else(|| match last {
            Some(e) => Error::Build(e.to_string()),
            None => bad(tr("there is no own S/MIME certificate to decrypt with")),
        })?
    } else {
        // Not encrypted: the entity is the message itself (only its MIME headers count).
        raw.to_vec()
    };

    // 2) If the entity is multipart/signed, check the signature and keep the content.
    let inner = match split(&entity) {
        Some((h, b)) => {
            let ctype = header_value(h, "content-type").unwrap_or_default();
            if ctype.to_ascii_lowercase().starts_with("multipart/signed") {
                let boundary = param(&ctype, "boundary").ok_or_else(|| bad(tr("no boundary")))?;
                let parts = multipart_parts(b, &boundary);
                let (content, sig) = match (parts.first(), parts.get(1)) {
                    (Some(c), Some(s)) => (c.clone(), s.clone()),
                    _ => return Err(bad(tr("incomplete signature"))),
                };
                let (sh, sb) = split(&sig).ok_or_else(|| bad(tr("unreadable signature")))?;
                let verification = if param(&ctype.to_ascii_lowercase(), "protocol")
                    .is_some_and(|p| p.contains("pgp"))
                {
                    pgp::verify_detached(&keys.pgp_known, &content, &String::from_utf8_lossy(sb))
                } else {
                    let der = decode_body(sh, sb);
                    signer_cert = smime::signer_cert(&der);
                    smime::verify_detached(&der, &content)
                };
                protection.signature = Some(verification);
                content
            } else if !protection.encrypted {
                return Err(bad(tr("not a protected message")));
            } else {
                entity.clone()
            }
        }
        None => entity.clone(),
    };

    // 3) New message: original headers (without the MIME ones) + inner entity.
    let mut out = Vec::new();
    for line in unfolded_headers(headers) {
        let name = line.split(':').next().unwrap_or_default().trim().to_ascii_lowercase();
        if name == "content-type"
            || name == "content-transfer-encoding"
            || name == "content-disposition"
        {
            continue;
        }
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(&inner);
    Ok(Opened { raw: out, protection, signer_cert })
}

fn bad(s: &str) -> Error {
    Error::Build(s.into())
}

/// Splits headers and body. The headers include their last line break.
fn split(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    if let Some(i) = find(raw, b"\r\n\r\n") {
        return Some((&raw[..i + 2], &raw[i + 4..]));
    }
    find(raw, b"\n\n").map(|i| (&raw[..i + 1], &raw[i + 2..]))
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// Unfolded headers (one line per header), keeping the original text.
fn unfolded_headers(headers: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(headers);
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if line.starts_with([' ', '\t'])
            && let Some(last) = out.last_mut()
        {
            last.push_str("\r\n");
            last.push_str(line);
            continue;
        }
        out.push(line.to_string());
    }
    out
}

fn header_value(headers: &[u8], name: &str) -> Option<String> {
    unfolded_headers(headers).into_iter().find_map(|l| {
        let (n, v) = l.split_once(':')?;
        n.trim().eq_ignore_ascii_case(name).then(|| v.replace("\r\n", " ").trim().to_string())
    })
}

fn param(value: &str, name: &str) -> Option<String> {
    value.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim().trim_matches('"').to_string())
    })
}

/// Parts of a multipart, byte by byte as they arrived (without the CRLF before the boundary).
fn multipart_parts(body: &[u8], boundary: &str) -> Vec<Vec<u8>> {
    let delim = format!("--{boundary}");
    let d = delim.as_bytes();
    let mut parts = Vec::new();
    let mut start: Option<usize> = None;
    let mut i = 0;
    while i < body.len() {
        let at_line_start = i == 0 || body[i - 1] == b'\n';
        if at_line_start && body[i..].starts_with(d) {
            if let Some(s) = start {
                // The line break before the boundary is not part of the content.
                let mut end = i;
                if end > s && body[end - 1] == b'\n' {
                    end -= 1;
                    if end > s && body[end - 1] == b'\r' {
                        end -= 1;
                    }
                }
                parts.push(body[s..end].to_vec());
            }
            let rest = &body[i + d.len()..];
            if rest.starts_with(b"--") {
                break;
            }
            // Skip to the end of the boundary line.
            let eol = rest.iter().position(|&c| c == b'\n').map(|p| p + 1).unwrap_or(rest.len());
            i += d.len() + eol;
            start = Some(i);
            continue;
        }
        i += 1;
    }
    parts
}

fn decode_body(headers: &[u8], body: &[u8]) -> Vec<u8> {
    let cte = header_value(headers, "content-transfer-encoding").unwrap_or_default();
    if cte.eq_ignore_ascii_case("base64") {
        let clean: String =
            String::from_utf8_lossy(body).chars().filter(|c| !c.is_whitespace()).collect();
        base64_decode(&clean)
    } else {
        body.to_vec()
    }
}

fn base64_decode(s: &str) -> Vec<u8> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let Some(v) = val(c) else { continue };
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests;
