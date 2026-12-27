// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures of people. They come from messages and servers, so before one is stored or drawn it is
//! checked that it is an image of a known kind and a reasonable size.

/// Bigger files are not taken as the picture of someone.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
/// Pixels per side. A tiny file can claim to be enormous and use up the memory when drawn.
const MAX_SIDE: u32 = 4096;

/// Media type of a picture that can be shown, or `None` if it cannot.
pub fn media_type(data: &[u8]) -> Option<&'static str> {
    if data.len() > MAX_BYTES {
        return None;
    }
    let (kind, (width, height)) = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        let side = |at| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
        ("image/png", (side(16)?, side(20)?))
    } else if data.starts_with(b"GIF8") {
        let side = |at| Some(u32::from(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?)));
        ("image/gif", (side(6)?, side(8)?))
    } else if data.starts_with(b"\xff\xd8\xff") {
        ("image/jpeg", jpeg_size(data)?)
    } else {
        return None;
    };
    ((1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height)).then_some(kind)
}

/// Size said by the frame header (SOF), after skipping the segments before it.
fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        // A marker may have any number of 0xFF before it.
        if *data.get(at)? != 0xff {
            return None;
        }
        while *data.get(at)? == 0xff {
            at += 1;
        }
        let marker = data[at];
        let short =
            |i: usize| Some(u32::from(u16::from_be_bytes([*data.get(i)?, *data.get(i + 1)?])));
        match marker {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return Some((short(at + 6)?, short(at + 4)?));
            }
            // The image data starts, or it ends, without having said its size.
            0xd9 | 0xda => return None,
            _ => at += 1 + short(at + 1)? as usize,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        v.extend(width.to_be_bytes());
        v.extend(height.to_be_bytes());
        v
    }

    #[test]
    fn only_images_of_a_reasonable_size() {
        assert_eq!(media_type(&png(48, 48)), Some("image/png"));
        assert_eq!(media_type(&png(0, 48)), None);
        assert_eq!(media_type(&png(100_000, 100_000)), None);
        assert_eq!(media_type(b"GIF89a\x30\0\x30\0"), Some("image/gif"));
        assert_eq!(media_type(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), None);
        assert_eq!(media_type(b""), None);
        let mut big = png(48, 48);
        big.resize(MAX_BYTES + 1, 0);
        assert_eq!(media_type(&big), None);

        let jpeg = |side: u8| {
            let mut v = b"\xff\xd8\xff\xe0\0\x04ab\xff\xff\xc0\0\x11\x08".to_vec();
            v.extend([side, 0, 0, 64, 3]);
            v
        };
        assert_eq!(media_type(&jpeg(1)), Some("image/jpeg"));
        assert_eq!(media_type(&jpeg(0x20)), None, "8192 pixels high");
        assert_eq!(media_type(&jpeg(1)[..14]), None, "cut short");
        assert_eq!(media_type(b"\xff\xd8\xff\xda\0\x02"), None);
    }
}
