// SPDX-License-Identifier: GPL-3.0-or-later
//! Mensajes firmados y cifrados: PGP/MIME (RFC 3156) y S/MIME (RFC 8551).
//!
//! Al enviar se construye la parte interior (texto y adjuntos) y se envuelve en
//! `multipart/signed`, `multipart/encrypted` o `application/pkcs7-mime`.
//! Al recibir se deshace el envoltorio y se devuelve la parte interior para
//! leerla como un mensaje normal.

use crate::{Error, Result};
use lettre::message::header::{ContentDisposition, ContentTransferEncoding, ContentType};
use lettre::message::{MultiPart, SinglePart};
use rustlook_core::{CryptoMethod, SecurityRequest};
use rustlook_crypto::{Verification, pgp, smime};

/// Quién firma.
pub enum Signer<'a> {
    Pgp { secret: &'a str, passphrase: &'a str },
    Smime(&'a smime::Identity),
}

/// Claves para enviar un mensaje protegido.
#[derive(Default)]
pub struct SecureKeys<'a> {
    pub signer: Option<Signer<'a>>,
    /// Claves públicas OpenPGP (armadura) o certificados PEM de todos los
    /// destinatarios y del remitente, para poder leer después lo enviado.
    pub recipients: Vec<String>,
}

/// Parte MIME de lettre: simple o compuesta.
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
    ContentType::parse(s).expect("tipo de contenido válido")
}

fn crypto_err(e: rustlook_crypto::Error) -> Error {
    Error::Build(e.to_string())
}

/// Lo que se firma: la parte tal cual va en el mensaje, sin el salto de línea
/// final, que pertenece al separador (RFC 1847).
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

/// Envuelve `inner` según `req`.
pub fn protect(inner: Part, req: &SecurityRequest, keys: &SecureKeys) -> Result<Part> {
    if req.is_plain() {
        return Ok(inner);
    }
    if req.encrypt && keys.recipients.is_empty() {
        return Err(Error::Build("no hay claves de los destinatarios para cifrar".into()));
    }
    let signer = match (req.sign, &keys.signer) {
        (false, _) => None,
        (true, Some(s)) => Some(s),
        (true, None) => return Err(Error::Build("no hay clave propia para firmar".into())),
    };
    match req.method {
        CryptoMethod::Pgp => {
            let pgp_signer = match signer {
                Some(Signer::Pgp { secret, passphrase }) => Some((*secret, *passphrase)),
                Some(Signer::Smime(_)) => {
                    return Err(Error::Build("la clave de firma no es OpenPGP".into()));
                }
                None => None,
            };
            if req.encrypt {
                let data = inner.formatted();
                let armored =
                    pgp::encrypt(&keys.recipients, pgp_signer, &data).map_err(crypto_err)?;
                Ok(Part::Multi(pgp_encrypted(armored)))
            } else {
                let (secret, pass) = pgp_signer.expect("firma pedida");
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
                    return Err(Error::Build("la clave de firma no es S/MIME".into()));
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
// Recepción

/// Cómo llegó protegido un mensaje.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Protection {
    pub method: CryptoMethod,
    pub encrypted: bool,
    /// `None` si no venía firmado.
    pub signature: Option<Verification>,
}

/// Claves para leer mensajes protegidos.
#[derive(Default)]
pub struct ReadKeys {
    /// Claves secretas OpenPGP propias, con su frase de paso.
    pub pgp_secrets: Vec<(String, String)>,
    /// Claves públicas OpenPGP conocidas (contactos y propias).
    pub pgp_known: Vec<String>,
    /// Identidades S/MIME propias.
    pub smime: Vec<smime::Identity>,
}

/// Resultado de abrir un mensaje protegido.
#[derive(Debug, Clone)]
pub struct Opened {
    /// Cabeceras del mensaje original con la parte interior como cuerpo:
    /// se puede analizar como un mensaje normal.
    pub raw: Vec<u8>,
    pub protection: Protection,
    /// Certificado S/MIME del firmante, para guardarlo y poder cifrarle.
    pub signer_cert: Option<String>,
}

/// Qué tipo de protección tiene el mensaje, sin abrirlo.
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
        // `signed-data` opaco (poco usado) se muestra tal cual.
        let signed_only = param(&ctype, "smime-type").is_some_and(|t| t == "signed-data");
        (!signed_only).then_some((CryptoMethod::Smime, true))
    } else {
        None
    }
}

/// Abre un mensaje protegido: descifra y comprueba la firma. `None` si no lo está.
pub fn open(raw: &[u8], keys: &ReadKeys) -> Option<Result<Opened>> {
    let (method, _) = detect(raw)?;
    Some(open_inner(raw, method, keys))
}

fn open_inner(raw: &[u8], method: CryptoMethod, keys: &ReadKeys) -> Result<Opened> {
    let (headers, body) = split(raw).ok_or_else(|| Error::Build("mensaje mal formado".into()))?;
    let top_ct = header_value(headers, "content-type").unwrap_or_default();
    let mut protection = Protection { method, encrypted: false, signature: None };
    let mut signer_cert = None;
    let lower = top_ct.to_ascii_lowercase();

    // 1) Descifrar si hace falta: el resultado es una entidad MIME.
    let entity: Vec<u8> = if lower.starts_with("multipart/encrypted") {
        let boundary = param(&top_ct, "boundary").ok_or_else(|| bad("sin separador"))?;
        let parts = multipart_parts(body, &boundary);
        let armored = parts
            .get(1)
            .and_then(|p| split(p))
            .map(|(_, b)| String::from_utf8_lossy(b).into_owned())
            .ok_or_else(|| bad("falta la parte cifrada"))?;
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
            None => bad("no hay clave OpenPGP propia para descifrar"),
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
            None => bad("no hay certificado S/MIME propio para descifrar"),
        })?
    } else {
        // Sin cifrar: la entidad es el propio mensaje (solo sus cabeceras MIME cuentan).
        raw.to_vec()
    };

    // 2) Si la entidad es multipart/signed, comprobar la firma y quedarse con el contenido.
    let inner = match split(&entity) {
        Some((h, b)) => {
            let ctype = header_value(h, "content-type").unwrap_or_default();
            if ctype.to_ascii_lowercase().starts_with("multipart/signed") {
                let boundary = param(&ctype, "boundary").ok_or_else(|| bad("sin separador"))?;
                let parts = multipart_parts(b, &boundary);
                let (content, sig) = match (parts.first(), parts.get(1)) {
                    (Some(c), Some(s)) => (c.clone(), s.clone()),
                    _ => return Err(bad("firma incompleta")),
                };
                let (sh, sb) = split(&sig).ok_or_else(|| bad("firma ilegible"))?;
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
                return Err(bad("no es un mensaje protegido"));
            } else {
                entity.clone()
            }
        }
        None => entity.clone(),
    };

    // 3) Mensaje nuevo: cabeceras originales (sin las MIME) + entidad interior.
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

/// Separa cabeceras y cuerpo. Las cabeceras incluyen su último salto de línea.
fn split(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    if let Some(i) = find(raw, b"\r\n\r\n") {
        return Some((&raw[..i + 2], &raw[i + 4..]));
    }
    find(raw, b"\n\n").map(|i| (&raw[..i + 1], &raw[i + 2..]))
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// Cabeceras desplegadas (una línea por cabecera), conservando el texto original.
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

/// Partes de un multipart, byte a byte como llegaron (sin el CRLF previo al separador).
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
                // El salto de línea antes del separador no es del contenido.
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
            // Saltar hasta el final de la línea del separador.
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
