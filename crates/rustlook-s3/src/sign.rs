// SPDX-License-Identifier: GPL-3.0-or-later
//! AWS Signature Version 4: signed requests and presigned links.

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::fmt::Write;

/// Longest life of a presigned link: the protocol does not allow more.
pub const MAX_EXPIRY_SECS: u64 = 7 * 24 * 60 * 60;

pub(crate) struct Signer<'a> {
    pub region: &'a str,
    pub access_key: &'a str,
    pub secret_key: &'a str,
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes keys of any length");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// Percent-encodes as S3 requires: everything but unreserved characters.
pub fn encode(s: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            b'/' if keep_slash => out.push('/'),
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

impl Signer<'_> {
    fn scope(&self, now: DateTime<Utc>) -> String {
        format!("{}/{}/s3/aws4_request", now.format("%Y%m%d"), self.region)
    }

    fn signature(&self, now: DateTime<Utc>, canonical_request: &str) -> String {
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{}\n{}\n{}",
            now.format("%Y%m%dT%H%M%SZ"),
            self.scope(now),
            sha256_hex(canonical_request.as_bytes())
        );
        let date = now.format("%Y%m%d").to_string();
        let mut key = hmac(format!("AWS4{}", self.secret_key).as_bytes(), &date);
        for part in [self.region, "s3", "aws4_request"] {
            key = hmac(&key, part);
        }
        hex(&hmac(&key, &to_sign))
    }

    /// `Authorization` header. `path` and `query` are already encoded; `headers` go in lower case and in
    /// alphabetical order, and must be sent with the request.
    pub fn authorization(
        &self,
        now: DateTime<Utc>,
        method: &str,
        path: &str,
        query: &str,
        headers: &[(&str, &str)],
        payload_sha256: &str,
    ) -> String {
        let canonical: String =
            headers.iter().map(|(k, v)| format!("{k}:{}\n", v.trim())).collect();
        let names = headers.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(";");
        let request = format!("{method}\n{path}\n{query}\n{canonical}\n{names}\n{payload_sha256}");
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{},SignedHeaders={names},Signature={}",
            self.access_key,
            self.scope(now),
            self.signature(now, &request)
        )
    }

    /// Query string that lets anyone GET `path` for `expires` seconds.
    pub fn presign_get(&self, now: DateTime<Utc>, host: &str, path: &str, expires: u64) -> String {
        let query = format!(
            "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential={}&X-Amz-Date={}\
             &X-Amz-Expires={}&X-Amz-SignedHeaders=host",
            encode(&format!("{}/{}", self.access_key, self.scope(now)), false),
            now.format("%Y%m%dT%H%M%SZ"),
            expires.clamp(1, MAX_EXPIRY_SECS)
        );
        let request = format!("GET\n{path}\n{query}\nhost:{host}\n\nhost\nUNSIGNED-PAYLOAD");
        format!("{query}&X-Amz-Signature={}", self.signature(now, &request))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    // Examples from the Amazon S3 documentation (Signature Version 4).
    const SIGNER: Signer = Signer {
        region: "us-east-1",
        access_key: "AKIAIOSFODNN7EXAMPLE",
        secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
    };
    const HOST: &str = "examplebucket.s3.amazonaws.com";

    fn day() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2013, 5, 24, 0, 0, 0).unwrap()
    }

    #[test]
    fn documented_header_signature() {
        let empty = sha256_hex(b"");
        let auth = SIGNER.authorization(
            day(),
            "GET",
            "/test.txt",
            "",
            &[
                ("host", HOST),
                ("range", "bytes=0-9"),
                ("x-amz-content-sha256", &empty),
                ("x-amz-date", "20130524T000000Z"),
            ],
            &empty,
        );
        assert!(
            auth.ends_with(
                "Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
            ),
            "{auth}"
        );
    }

    #[test]
    fn documented_presigned_link() {
        let q = SIGNER.presign_get(day(), HOST, "/test.txt", 86400);
        assert!(
            q.ends_with(
                "X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
            ),
            "{q}"
        );
    }

    #[test]
    fn links_never_exceed_seven_days() {
        assert!(SIGNER.presign_get(day(), HOST, "/a", u64::MAX).contains("X-Amz-Expires=604800&"));
    }

    #[test]
    fn encodes_like_s3() {
        assert_eq!(encode("a b/ñ+.pdf", true), "a%20b/%C3%B1%2B.pdf");
        assert_eq!(encode("a/b", false), "a%2Fb");
    }
}
