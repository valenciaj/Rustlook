// SPDX-License-Identifier: GPL-3.0-or-later
//! Files encrypted with a key of our own, to leave them on a server that must not read them.
//!
//! AES-256-GCM. A sealed file is `RLK1`, the 12-byte nonce, the encrypted content and the
//! 16-byte tag. The tag also covers the file's name, so that one cannot be passed off as another.

use crate::{Error, Result};
use openssl::error::ErrorStack;
use openssl::hash::MessageDigest;
use openssl::pkey::PKey;
use openssl::sign::Signer;
use openssl::symm::{Cipher, decrypt_aead, encrypt_aead};
use rustlook_i18n::tr;

const MAGIC: &[u8; 4] = b"RLK1";
const NONCE: usize = 12;
const TAG: usize = 16;

/// Keys to encrypt the content and to name the files, both derived from one secret.
pub struct SealKey {
    content: Vec<u8>,
    names: Vec<u8>,
}

fn hmac(key: &[u8], data: &[u8]) -> std::result::Result<Vec<u8>, ErrorStack> {
    let key = PKey::hmac(key)?;
    let mut signer = Signer::new(MessageDigest::sha256(), &key)?;
    signer.update(data)?;
    signer.sign_to_vec()
}

fn failed(e: ErrorStack) -> Error {
    Error::Encrypt(e.to_string())
}

impl SealKey {
    /// `secret` must be random and hold at least 256 bits.
    pub fn new(secret: &[u8]) -> Result<Self> {
        Ok(Self {
            content: hmac(secret, b"rustlook sealed content").map_err(failed)?,
            names: hmac(secret, b"rustlook sealed name").map_err(failed)?,
        })
    }

    /// Name for some content: always the same one, but without the key nobody can tell whether
    /// it is that of a file they know, as they could with a plain hash.
    pub fn name(&self, data: &[u8]) -> Result<String> {
        let mac = hmac(&self.names, data).map_err(failed)?;
        Ok(mac.iter().map(|b| format!("{b:02x}")).collect())
    }

    pub fn seal(&self, name: &str, data: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0; NONCE];
        openssl::rand::rand_bytes(&mut nonce).map_err(failed)?;
        let mut tag = [0; TAG];
        let cipher = Cipher::aes_256_gcm();
        let sealed =
            encrypt_aead(cipher, &self.content, Some(&nonce), name.as_bytes(), data, &mut tag)
                .map_err(failed)?;
        Ok([MAGIC.as_slice(), &nonce, &sealed, &tag].concat())
    }

    /// Fails if the file was altered, has another name or was sealed with another key.
    pub fn open(&self, name: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        let bad = || Error::Decrypt(tr("the file is damaged or has another key").into());
        let rest = sealed.strip_prefix(MAGIC).ok_or_else(bad)?;
        let (nonce, rest) = rest.split_at_checked(NONCE).ok_or_else(bad)?;
        let (data, tag) = rest.split_last_chunk::<TAG>().ok_or_else(bad)?;
        let cipher = Cipher::aes_256_gcm();
        decrypt_aead(cipher, &self.content, Some(nonce), name.as_bytes(), data, tag)
            .map_err(|_| bad())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let key = SealKey::new(&[7; 32]).unwrap();
        for data in [b"".as_slice(), b"hola", &[1; 100_000]] {
            let sealed = key.seal("a", data).unwrap();
            assert_eq!(sealed.len(), data.len() + 32);
            assert_eq!(key.open("a", &sealed).unwrap(), data);
            // Never the same twice.
            assert_ne!(key.seal("a", data).unwrap(), sealed);
        }
    }

    #[test]
    fn altered_files_do_not_open() {
        let key = SealKey::new(&[7; 32]).unwrap();
        let sealed = key.seal("a", b"secreto").unwrap();
        assert!(!sealed.windows(7).any(|w| w == b"secreto"));
        assert!(key.open("b", &sealed).is_err());
        assert!(SealKey::new(&[8; 32]).unwrap().open("a", &sealed).is_err());
        for i in 0..sealed.len() {
            let mut other = sealed.clone();
            other[i] ^= 1;
            assert!(key.open("a", &other).is_err(), "{i}");
            assert!(key.open("a", &sealed[..i]).is_err(), "{i}");
        }
    }

    #[test]
    fn names_depend_on_the_key() {
        let (a, b) = (SealKey::new(&[7; 32]).unwrap(), SealKey::new(&[8; 32]).unwrap());
        assert_eq!(a.name(b"x").unwrap(), a.name(b"x").unwrap());
        assert_ne!(a.name(b"x").unwrap(), a.name(b"y").unwrap());
        assert_ne!(a.name(b"x").unwrap(), b.name(b"x").unwrap());
        assert_eq!(a.name(b"x").unwrap().len(), 64);
    }
}
