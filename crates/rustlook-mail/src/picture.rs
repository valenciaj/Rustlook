// SPDX-License-Identifier: GPL-3.0-or-later
//! Picture of the sender that a message brings in its headers: `Face` (a small colour PNG) or
//! `X-Face` (black and white). Whoever writes the message chooses it: it proves nothing.

use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use mail_parser::MessageParser;
use rustlook_core::photo;

/// Some programs leave out the final `=`.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// The picture as an image file. `raw` may be only the start of the message.
pub fn sender_picture(raw: &[u8]) -> Option<Vec<u8>> {
    let msg = MessageParser::default().parse_headers(raw)?;
    let face = || {
        let mut text = msg.header_raw("Face")?.to_string();
        text.retain(|c| !c.is_ascii_whitespace());
        BASE64.decode(text).ok().filter(|d| photo::media_type(d).is_some())
    };
    face().or_else(|| crate::xface::to_png(msg.header_raw("X-Face")?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xface::tests::FACE;

    #[test]
    fn face_goes_before_x_face() {
        let png = crate::xface::to_png(FACE).unwrap();
        let text = BASE64.encode(&png);
        let folded: Vec<&str> =
            text.as_bytes().chunks(60).map(|c| std::str::from_utf8(c).unwrap()).collect();
        let face = format!("Face: {}\r\n", folded.join("\r\n "));
        let x_face = format!("X-Face:{}\r\n", FACE.replace('\n', "\r\n"));
        let message = |headers: &str| {
            format!("From: ana@example.org\r\n{headers}Subject: Hola\r\n\r\nFace: no\r\n")
                .into_bytes()
        };
        assert_eq!(sender_picture(&message(&face)).as_ref(), Some(&png));
        assert_eq!(sender_picture(&message(&x_face)).as_ref(), Some(&png));
        assert_eq!(sender_picture(&message(&format!("Face: aG9sYQ==\r\n{x_face}"))), Some(png));
        assert_eq!(sender_picture(&message("Face: aG9sYQ==\r\n")), None, "not an image");
        assert_eq!(sender_picture(&message("")), None);
    }
}
