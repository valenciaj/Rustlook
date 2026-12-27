// SPDX-License-Identifier: GPL-3.0-or-later
//! `X-Face` header: a black and white picture of 48×48, compressed as text.
//!
//! This is a translation to Rust, for Rustlook, of the decompressor of compface. Changes: only
//! decompression, without global state, and giving up on wrong input. The tables of `xface.bin` are
//! those of its `data.h`, with one bit for each value. The author allowed distributing modified
//! versions with this notice, and withdrew the "no monies are exchanged" of the source files (see
//! `debian/copyright` in Debian's libcompface):
//!
//! > Compface - 48x48x1 image compression and decompression
//! > Copyright (c) James Ashton 1990.
//! > Written 89/11/11
//! >
//! > Feel free to distribute this source at will so long as the above
//! > message and this message are included in full.

pub const SIDE: usize = 48;
const PIXELS: usize = SIDE * SIDE;
/// Of the compressed number. A real one never gets there.
const MAX_BYTES: usize = PIXELS * 2 / 8;

/// Guess of each pixel from its neighbours. One table for each distance to the edges, one after the
/// other: the numbers are where each one starts.
static GUESSES: &[u8; 779] = include_bytes!("xface.bin");
/// By row (any other, 2, 1) and column (any other, 1, 2, 47).
const TABLES: [[usize; 4]; 3] =
    [[0, 4740, 4228, 5060], [4096, 6116, 6084, 6156], [4224, 6222, 6220, 6227]];

/// Range and offset of each value, out of 256.
type Prob = (u16, u16);
/// Of black, grey and white in each level of the tree.
const LEVELS: [[Prob; 3]; 4] = [
    [(1, 255), (251, 0), (4, 251)],
    [(1, 255), (200, 0), (55, 200)],
    [(33, 223), (159, 0), (64, 159)],
    [(131, 0), (0, 0), (125, 131)],
];
/// Of each pattern of 2×2 pixels.
const PATTERNS: [Prob; 16] = [
    (0, 0),
    (38, 0),
    (38, 38),
    (13, 152),
    (38, 76),
    (13, 165),
    (13, 178),
    (6, 230),
    (38, 114),
    (13, 191),
    (13, 204),
    (6, 236),
    (13, 217),
    (6, 242),
    (5, 248),
    (3, 253),
];

/// Big number, with its lowest byte first.
struct Number(Vec<u8>);

impl Number {
    /// `self = self * by + add`.
    fn grow(&mut self, by: u16, add: u16) {
        let mut carry = u32::from(add);
        for b in &mut self.0 {
            carry += u32::from(*b) * u32::from(by);
            *b = carry as u8;
            carry >>= 8;
        }
        while carry > 0 {
            self.0.push(carry as u8);
            carry >>= 8;
        }
    }

    /// Takes out the next value: which of `probs` it is.
    fn pop(&mut self, probs: &[Prob]) -> Option<usize> {
        let low = if self.0.is_empty() { 0 } else { u16::from(self.0.remove(0)) };
        let i = probs.iter().position(|(range, from)| (*from..from + range).contains(&low))?;
        self.grow(probs[i].0, low - probs[i].1);
        Some(i)
    }
}

/// The pixels, by rows; `true` is black. `None` if it is not a picture.
pub fn decode(text: &str) -> Option<Vec<bool>> {
    let mut n = Number(Vec::new());
    for c in text.bytes().filter(|c| (b'!'..=b'~').contains(c)) {
        n.grow(94, u16::from(c - b'!'));
        if n.0.len() > MAX_BYTES {
            return None;
        }
    }
    if n.0.is_empty() {
        return None;
    }
    let mut f = vec![false; PIXELS];
    for block in 0..9 {
        tree(&mut n, &mut f, block / 3 * 16 * SIDE + block % 3 * 16, 16, 0)?;
    }
    guess(&mut f);
    Some(f)
}

fn quarters(at: usize, side: usize) -> [usize; 4] {
    let half = side / 2;
    [at, at + half, at + half * SIDE, at + half * SIDE + half]
}

fn tree(n: &mut Number, f: &mut [bool], at: usize, side: usize, level: usize) -> Option<()> {
    match n.pop(LEVELS.get(level)?)? {
        0 => greys(n, f, at, side),
        1 => quarters(at, side).into_iter().try_for_each(|q| tree(n, f, q, side / 2, level + 1)),
        _ => Some(()),
    }
}

fn greys(n: &mut Number, f: &mut [bool], at: usize, side: usize) -> Option<()> {
    if side > 3 {
        return quarters(at, side).into_iter().try_for_each(|q| greys(n, f, q, side / 2));
    }
    let pattern = n.pop(&PATTERNS)?;
    for (bit, p) in [at, at + 1, at + SIDE, at + SIDE + 1].into_iter().enumerate() {
        f[p] |= pattern >> bit & 1 == 1;
    }
    Some(())
}

/// What was compressed is where the guess fails. The original counts columns from 0, but compares
/// them as if they started at 1; that is part of the format.
fn guess(f: &mut [bool]) {
    for y in 0..SIDE {
        for x in 0..SIDE {
            let mut k = 0;
            for l in (x as isize - 2)..=(x as isize + 2) {
                for m in (y as isize - 2)..=(y as isize) {
                    if l >= x as isize && m == y as isize {
                        continue;
                    }
                    if l > 0 && l <= SIDE as isize && m > 0 {
                        k = k * 2 + usize::from(f[l as usize + m as usize * SIDE]);
                    }
                }
            }
            let column = match x {
                1 => 1,
                2 => 2,
                47 => 3,
                _ => 0,
            };
            let row = match y {
                1 => 2,
                2 => 1,
                _ => 0,
            };
            let bit = TABLES[row][column] + k;
            f[x + y * SIDE] ^= GUESSES[bit / 8] >> (7 - bit % 8) & 1 == 1;
        }
    }
}

/// The same picture as a PNG, on white.
pub fn to_png(text: &str) -> Option<Vec<u8>> {
    let pixels = decode(text)?;
    let mut rows = Vec::with_capacity(SIDE * (1 + SIDE / 8));
    for row in pixels.chunks(SIDE) {
        rows.push(0); // Without a filter.
        rows.extend(
            row.chunks(8).map(|c| c.iter().fold(0u8, |b, black| b << 1 | u8::from(!black))),
        );
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        let start = out.len() + 4;
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(data);
        let sum = crc32fast::hash(&out[start..]);
        out.extend(sum.to_be_bytes());
    };
    // Width, height, 1 bit per pixel, greyscale.
    chunk(b"IHDR", &[0, 0, 0, SIDE as u8, 0, 0, 0, SIDE as u8, 1, 0, 0, 0, 0]);
    chunk(b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&rows, 6));
    chunk(b"IEND", &[]);
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Made with the original `compface` from the picture that `face` draws.
    pub const FACE: &str = r#" "B`@AlW,,l:r_-Mz{R_=0wr(us,p!pPt{oCg;CoA>k%T!b!-vB]JG~|"vbX#]xGz?a.]y(n
 9)TxrW33OGf>S)Q{CY9q[,9th0Pn({14(tid8JKR9E&JPh<yfHV|bzZ-C!"-~g0]"#;

    /// Outline, eyes and mouth, in squared half pixels.
    fn face(x: i32, y: i32) -> bool {
        let from_centre = (2 * x - 47).pow(2) + (2 * y - 47).pow(2);
        let eye = |cx: i32| (x - cx).pow(2) + (y - 18).pow(2) < 9;
        (1601..1960).contains(&from_centre)
            || eye(16)
            || eye(31)
            || ((361..520).contains(&from_centre) && y > 27)
    }

    #[test]
    fn decodes_like_the_original() {
        let pixels = decode(FACE).unwrap();
        for (i, black) in pixels.iter().enumerate() {
            let (x, y) = ((i % SIDE) as i32, (i / SIDE) as i32);
            assert_eq!(*black, face(x, y), "{x},{y}");
        }
        let png = to_png(FACE).unwrap();
        assert_eq!(rustlook_core::photo::media_type(&png), Some("image/png"));
    }

    #[test]
    fn wrong_input_does_not_break_it() {
        assert_eq!(decode(""), None);
        assert_eq!(decode("  \r\n ñ"), None);
        assert_eq!(decode(&"~".repeat(5000)), None);
        for text in ["hola", "!", "!!!!", "~~~~~~~~~~~~~~~~~~~~~~~~", "https://example.org/a.png"] {
            let _ = decode(text);
        }
    }
}
