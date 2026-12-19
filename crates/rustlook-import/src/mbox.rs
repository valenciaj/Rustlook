// SPDX-License-Identifier: GPL-3.0-or-later
//! Lectura de ficheros mbox (mboxo/mboxrd, los de Thunderbird, mutt o readpst).
//!
//! Se lee línea a línea para no cargar en memoria ficheros de varios GB.

use crate::Result;
use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// Mensaje sacado de un mbox, listo para subirlo por IMAP.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MboxMessage {
    /// Mensaje RFC 5322 con saltos de línea CRLF, sin la línea `From ` ni las
    /// cabeceras locales de Thunderbird (`X-Mozilla-*`).
    pub raw: Vec<u8>,
    pub seen: bool,
    pub answered: bool,
    pub flagged: bool,
    pub draft: bool,
    /// Borrado en el programa de origen (pendiente de compactar).
    pub deleted: bool,
    /// Etiquetas de Thunderbird (`X-Mozilla-Keys`, p. ej. `$label1`).
    pub keywords: Vec<String>,
    /// Fecha de llegada (línea `From ` o, si no, cabecera `Date`).
    pub date: Option<DateTime<FixedOffset>>,
    /// Message-ID sin `<>`.
    pub message_id: Option<String>,
}

/// Recorre los mensajes de un mbox.
pub struct MboxReader<R> {
    input: R,
    /// Línea `From ` ya leída que abre el mensaje siguiente.
    pending_from: Option<Vec<u8>>,
    done: bool,
}

impl MboxReader<BufReader<File>> {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self::new(BufReader::with_capacity(256 * 1024, File::open(path)?)))
    }
}

impl<R: BufRead> MboxReader<R> {
    pub fn new(input: R) -> Self {
        Self { input, pending_from: None, done: false }
    }

    fn read_line(&mut self, buf: &mut Vec<u8>) -> std::io::Result<bool> {
        buf.clear();
        Ok(self.input.read_until(b'\n', buf)? > 0)
    }

    fn next_message(&mut self) -> Result<Option<MboxMessage>> {
        let mut line = Vec::new();
        // Buscar la primera línea `From ` (se ignora lo que haya antes).
        let from_line = match self.pending_from.take() {
            Some(l) => l,
            None => loop {
                if !self.read_line(&mut line)? {
                    self.done = true;
                    return Ok(None);
                }
                if line.starts_with(b"From ") {
                    break std::mem::take(&mut line);
                }
            },
        };
        let mut lines: Vec<Vec<u8>> = Vec::new();
        let mut prev_blank = false;
        loop {
            if !self.read_line(&mut line)? {
                self.done = true;
                break;
            }
            let content = trim_eol(&line);
            if content.starts_with(b"From ") && (prev_blank || looks_like_from_line(content)) {
                self.pending_from = Some(std::mem::take(&mut line));
                break;
            }
            prev_blank = content.is_empty();
            lines.push(std::mem::take(&mut line));
        }
        // La línea en blanco que separa del siguiente mensaje no es del mensaje.
        if lines.last().is_some_and(|l| trim_eol(l).is_empty()) {
            lines.pop();
        }
        Ok(Some(build(&from_line, lines, true)))
    }
}

impl<R: BufRead> Iterator for MboxReader<R> {
    type Item = Result<MboxMessage>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done && self.pending_from.is_none() {
            return None;
        }
        self.next_message().transpose()
    }
}

fn trim_eol(l: &[u8]) -> &[u8] {
    let l = l.strip_suffix(b"\n").unwrap_or(l);
    l.strip_suffix(b"\r").unwrap_or(l)
}

/// `From remitente Thu Aug 23 22:49:51 2001` (formato asctime al final).
fn looks_like_from_line(l: &[u8]) -> bool {
    let s = String::from_utf8_lossy(l);
    let parts: Vec<&str> = s.split_whitespace().collect();
    parts.len() >= 7
        && parts.iter().any(|p| p.len() == 8 && p.as_bytes()[2] == b':' && p.as_bytes()[5] == b':')
        && parts.last().is_some_and(|y| y.len() == 4 && y.bytes().all(|b| b.is_ascii_digit()))
}

/// Fecha de la línea `From ` (asctime, en UTC por convenio).
fn from_line_date(l: &[u8]) -> Option<DateTime<FixedOffset>> {
    let s = String::from_utf8_lossy(trim_eol(l));
    let parts: Vec<&str> = s.split_whitespace().collect();
    // Las 5 últimas: día-semana mes día hora año.
    let tail = parts.get(parts.len().checked_sub(5)?..)?.join(" ");
    let naive = NaiveDateTime::parse_from_str(&tail, "%a %b %e %H:%M:%S %Y").ok()?;
    Some(Utc.from_utc_datetime(&naive).fixed_offset())
}

fn header_value<'a>(name: &str, line: &'a [u8]) -> Option<&'a str> {
    let s = std::str::from_utf8(line).ok()?;
    let (n, v) = s.split_once(':')?;
    n.eq_ignore_ascii_case(name).then(|| v.trim())
}

pub(crate) fn build(from_line: &[u8], lines: Vec<Vec<u8>>, unescape: bool) -> MboxMessage {
    let mut m = MboxMessage::default();
    let mut raw = Vec::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
    let mut in_headers = true;
    let mut skipping_header = false;
    for line in &lines {
        let content = trim_eol(line);
        if in_headers {
            if content.is_empty() {
                in_headers = false;
            } else if content[0] == b' ' || content[0] == b'\t' {
                // Continuación de la cabecera anterior.
                if skipping_header {
                    continue;
                }
            } else {
                skipping_header = false;
                if let Some(v) = header_value("X-Mozilla-Status", content) {
                    if let Ok(bits) = u32::from_str_radix(v, 16) {
                        m.seen |= bits & 0x0001 != 0;
                        m.answered |= bits & 0x0002 != 0;
                        m.flagged |= bits & 0x0004 != 0;
                        m.deleted |= bits & 0x0008 != 0;
                    }
                    skipping_header = true;
                } else if let Some(v) = header_value("X-Mozilla-Keys", content) {
                    m.keywords.extend(
                        v.split_whitespace()
                            .filter(|k| k.bytes().all(is_atom_char))
                            .map(str::to_string),
                    );
                    skipping_header = true;
                } else if content.len() >= 10 && content[..10].eq_ignore_ascii_case(b"X-Mozilla-") {
                    skipping_header = true;
                } else if let Some(v) = header_value("Status", content) {
                    m.seen |= v.contains('R');
                } else if let Some(v) = header_value("X-Status", content) {
                    m.answered |= v.contains('A');
                    m.flagged |= v.contains('F');
                    m.deleted |= v.contains('D');
                    m.draft |= v.contains('T');
                }
                if skipping_header {
                    continue;
                }
            }
        }
        // mboxrd: «>From », «>>From »... pierden un «>».
        let body = if unescape && !in_headers && content.starts_with(b">") {
            let n = content.iter().take_while(|&&b| b == b'>').count();
            if content[n..].starts_with(b"From ") { &content[1..] } else { content }
        } else {
            content
        };
        raw.extend_from_slice(body);
        raw.extend_from_slice(b"\r\n");
    }
    let headers = mail_parser::MessageParser::new().parse_headers(&raw[..]);
    if let Some(h) = &headers {
        m.message_id = h.message_id().map(str::to_string);
        m.date = from_line_date(from_line).or_else(|| {
            let d = h.date()?;
            DateTime::parse_from_rfc3339(&d.to_rfc3339()).ok()
        });
    } else {
        m.date = from_line_date(from_line);
    }
    m.raw = raw;
    m
}

/// Caracteres válidos en una palabra clave IMAP (atom).
fn is_atom_char(b: u8) -> bool {
    b.is_ascii_graphic() && !b"(){%*\"\\]".contains(&b)
}

/// Un mensaje suelto (fichero `.eml` o de un Maildir), con las flags de Maildir
/// (`S` leído, `R` respondido, `F` destacado, `T` borrado, `D` borrador).
pub fn single_message(data: &[u8], maildir_flags: &str) -> MboxMessage {
    let lines = data.split_inclusive(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
    let mut m = build(b"", lines, false);
    m.seen |= maildir_flags.contains('S');
    m.answered |= maildir_flags.contains('R');
    m.flagged |= maildir_flags.contains('F');
    m.deleted |= maildir_flags.contains('T');
    m.draft |= maildir_flags.contains('D');
    m
}

/// ¿Empieza como un mbox? (primera línea `From `).
pub fn is_mbox(path: &Path) -> bool {
    let mut buf = [0u8; 5];
    File::open(path).and_then(|mut f| f.read_exact(&mut buf)).is_ok() && &buf == b"From "
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "From - Thu Aug 23 22:49:51 2001\n\
X-Mozilla-Status: 0005\n\
X-Mozilla-Status2: 00000000\n\
X-Mozilla-Keys: $label1 importante                                   \n\
Message-ID: <uno@ejemplo.es>\n\
Date: Thu, 23 Aug 2001 15:49:51 -0700\n\
From: Ana <ana@ejemplo.es>\n\
Subject: Hola\n\
\n\
Primera línea\n\
>From aquí escapado\n\
>>From doble\n\
\n\
From luis@ejemplo.es Fri Aug 24 10:00:00 2001\n\
Status: RO\n\
X-Status: AT\n\
Subject: Segundo\n\
\n\
Cuerpo\n\
From aquí no se corta (no hay línea en blanco)\n\
\n\
From MAILER-DAEMON Sat Aug 25 10:00:00 2001\n\
X-Mozilla-Status: 0009\n\
Subject: Borrado\n\
\n\
x\n";

    #[test]
    fn reads_messages_and_flags() {
        let all: Vec<MboxMessage> =
            MboxReader::new(SAMPLE.as_bytes()).collect::<Result<_>>().unwrap();
        assert_eq!(all.len(), 3);

        let a = &all[0];
        assert!(a.seen && a.flagged && !a.answered && !a.deleted);
        assert_eq!(a.keywords, ["$label1", "importante"]);
        assert_eq!(a.message_id.as_deref(), Some("uno@ejemplo.es"));
        assert_eq!(a.date.unwrap().to_rfc3339(), "2001-08-23T22:49:51+00:00");
        let text = String::from_utf8(a.raw.clone()).unwrap();
        assert!(!text.contains("X-Mozilla"), "{text}");
        assert!(text.starts_with("Message-ID: <uno@ejemplo.es>\r\n"));
        assert!(text.ends_with("Primera línea\r\nFrom aquí escapado\r\n>From doble\r\n"));

        let b = &all[1];
        assert!(b.seen && b.answered && b.draft && !b.flagged);
        assert!(String::from_utf8_lossy(&b.raw).contains("From aquí no se corta"));

        assert!(all[2].deleted && all[2].seen);
    }

    #[test]
    fn date_header_when_no_from_date() {
        let s = "From -\nDate: Mon, 2 Jan 2023 10:00:00 +0100\nSubject: x\n\nhola\n";
        let m = MboxReader::new(s.as_bytes()).next().unwrap().unwrap();
        assert_eq!(m.date.unwrap().to_rfc3339(), "2023-01-02T10:00:00+01:00");
        assert_eq!(m.raw, b"Date: Mon, 2 Jan 2023 10:00:00 +0100\r\nSubject: x\r\n\r\nhola\r\n");
    }

    #[test]
    fn empty_and_garbage() {
        assert_eq!(MboxReader::new(&b""[..]).count(), 0);
        assert_eq!(MboxReader::new(&b"no es un mbox\n"[..]).count(), 0);
    }
}
