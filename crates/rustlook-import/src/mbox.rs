// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading mbox files (mboxo/mboxrd, those of Thunderbird, mutt or readpst) and writing them
//! (mboxrd).
//!
//! They are read line by line so files of several GB are not loaded into memory.

use crate::Result;
use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;

/// Message taken from an mbox, ready to upload over IMAP.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MboxMessage {
    /// RFC 5322 message with CRLF line endings, without the `From ` line or Thunderbird's local
    /// headers (`X-Mozilla-*`).
    pub raw: Vec<u8>,
    pub seen: bool,
    pub answered: bool,
    pub flagged: bool,
    pub draft: bool,
    /// Deleted in the source program (pending compaction).
    pub deleted: bool,
    /// Thunderbird labels (`X-Mozilla-Keys`, e.g. `$label1`).
    pub keywords: Vec<String>,
    /// Arrival date (`From ` line or, failing that, the `Date` header).
    pub date: Option<DateTime<FixedOffset>>,
    /// Message-ID without `<>`.
    pub message_id: Option<String>,
}

/// Iterates over the messages of an mbox.
pub struct MboxReader<R> {
    input: R,
    /// `From ` line already read that opens the next message.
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
        // Look for the first `From ` line (anything before it is ignored).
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
        // The blank line that separates the next message is not part of the message.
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

/// `From sender Thu Aug 23 22:49:51 2001` (asctime format at the end).
fn looks_like_from_line(l: &[u8]) -> bool {
    let s = String::from_utf8_lossy(l);
    let parts: Vec<&str> = s.split_whitespace().collect();
    parts.len() >= 7
        && parts.iter().any(|p| p.len() == 8 && p.as_bytes()[2] == b':' && p.as_bytes()[5] == b':')
        && parts.last().is_some_and(|y| y.len() == 4 && y.bytes().all(|b| b.is_ascii_digit()))
}

/// Date of the `From ` line (asctime, in UTC by convention).
fn from_line_date(l: &[u8]) -> Option<DateTime<FixedOffset>> {
    let s = String::from_utf8_lossy(trim_eol(l));
    let parts: Vec<&str> = s.split_whitespace().collect();
    // The last 5: weekday month day time year.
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
                // Continuation of the previous header.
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
                    // In an mbox it belongs to the program that wrote it, not to the message.
                    skipping_header = unescape;
                } else if let Some(v) = header_value("X-Status", content) {
                    m.answered |= v.contains('A');
                    m.flagged |= v.contains('F');
                    m.deleted |= v.contains('D');
                    m.draft |= v.contains('T');
                    skipping_header = unescape;
                }
                if skipping_header {
                    continue;
                }
            }
        }
        // mboxrd: ">From ", ">>From "... lose one ">".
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

/// Characters valid in an IMAP keyword (atom).
fn is_atom_char(b: u8) -> bool {
    b.is_ascii_graphic() && !b"(){%*\"\\]".contains(&b)
}

/// A single message (`.eml` file or from a Maildir), with the Maildir flags (`S` read, `R`
/// answered, `F` starred, `T` deleted, `D` draft).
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

/// State of a message written to an mbox.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MboxState<'a> {
    /// Address of the sender, for the `From ` line.
    pub sender: Option<&'a str>,
    pub date: DateTime<Utc>,
    pub seen: bool,
    pub answered: bool,
    pub flagged: bool,
    pub draft: bool,
    pub keywords: Vec<String>,
}

/// Headers with which the programs keep the state of a message in an mbox.
fn is_state_header(line: &[u8]) -> bool {
    let name = line.split(|&b| b == b':').next().unwrap_or_default();
    [&b"Status"[..], b"X-Status", b"X-Mozilla-Status", b"X-Mozilla-Status2", b"X-Mozilla-Keys"]
        .iter()
        .any(|h| name.eq_ignore_ascii_case(h))
}

/// Adds a message to an mbox (mboxrd, with LF line endings). Its state goes both in
/// Thunderbird's headers and in those of mutt, Evolution or Apple Mail.
pub fn write_message(
    out: &mut impl Write,
    raw: &[u8],
    state: &MboxState<'_>,
) -> std::io::Result<()> {
    let sender = state
        .sender
        .filter(|s| !s.is_empty() && !s.contains(|c: char| c.is_whitespace() || c.is_control()))
        .unwrap_or("MAILER-DAEMON");
    writeln!(out, "From {sender} {}", state.date.format("%a %b %e %H:%M:%S %Y"))?;
    let bits =
        u32::from(state.seen) | u32::from(state.answered) << 1 | u32::from(state.flagged) << 2;
    writeln!(out, "X-Mozilla-Status: {bits:04x}\nX-Mozilla-Status2: 00000000")?;
    let keywords: Vec<&str> =
        state.keywords.iter().map(String::as_str).filter(|k| k.bytes().all(is_atom_char)).collect();
    if !keywords.is_empty() {
        writeln!(out, "X-Mozilla-Keys: {}", keywords.join(" "))?;
    }
    writeln!(out, "Status: {}O", if state.seen { "R" } else { "" })?;
    let flags: String = [(state.answered, 'A'), (state.flagged, 'F'), (state.draft, 'T')]
        .iter()
        .filter_map(|(on, c)| on.then_some(*c))
        .collect();
    if !flags.is_empty() {
        writeln!(out, "X-Status: {flags}")?;
    }
    let mut in_headers = true;
    let mut skipping_header = false;
    for line in raw.split_inclusive(|&b| b == b'\n') {
        let line = trim_eol(line);
        if in_headers {
            if line.is_empty() {
                in_headers = false;
            } else if !(line[0] == b' ' || line[0] == b'\t') {
                skipping_header = is_state_header(line);
            }
            if in_headers && skipping_header {
                continue;
            }
        }
        let quotes = line.iter().take_while(|&&b| b == b'>').count();
        if line[quotes..].starts_with(b"From ") {
            out.write_all(b">")?;
        }
        out.write_all(line)?;
        out.write_all(b"\n")?;
    }
    out.write_all(b"\n")
}

/// Does it start like an mbox? (first line `From `).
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
    fn written_messages_are_read_back() {
        let raw =
            b"Message-ID: <uno@ejemplo.es>\r\nStatus: open\r\n folded\r\nSubject: Hola\r\n\r\n\
            From aqu\xed\r\n>From all\xe1\r\n\r\nFrom x Thu Aug 23 22:49:51 2001\r\n\r\n";
        let state = MboxState {
            sender: Some("ana@ejemplo.es"),
            date: Utc.with_ymd_and_hms(2023, 1, 2, 10, 0, 0).unwrap(),
            seen: true,
            flagged: true,
            draft: true,
            keywords: vec!["$label1".into(), "no vale".into()],
            ..Default::default()
        };
        let mut out = Vec::new();
        write_message(&mut out, raw, &state).unwrap();
        // Without a line ending, and with a sender that would break the `From ` line.
        let odd = MboxState { sender: Some("a b\nFrom"), date: state.date, ..Default::default() };
        write_message(&mut out, b"Subject: Dos\n\nfin", &odd).unwrap();
        assert!(out.starts_with(b"From ana@ejemplo.es Mon Jan  2 10:00:00 2023\n"));
        assert!(!out.contains(&b'\r'));

        let all: Vec<_> = MboxReader::new(&out[..]).collect::<Result<_>>().unwrap();
        assert_eq!(all.len(), 2);
        let a = &all[0];
        assert!(a.seen && a.flagged && a.draft && !a.answered && !a.deleted);
        assert_eq!(a.keywords, ["$label1"]);
        assert_eq!(a.date.unwrap().to_rfc3339(), "2023-01-02T10:00:00+00:00");
        let expected = String::from_utf8_lossy(raw).replace("Status: open\r\n folded\r\n", "");
        assert_eq!(String::from_utf8_lossy(&a.raw), expected);
        assert_eq!(all[1].raw, b"Subject: Dos\r\n\r\nfin\r\n");
        assert!(!all[1].seen);
    }

    #[test]
    fn empty_and_garbage() {
        assert_eq!(MboxReader::new(&b""[..]).count(), 0);
        assert_eq!(MboxReader::new(&b"no es un mbox\n"[..]).count(), 0);
    }
}
