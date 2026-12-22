// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows keyring: one file per secret, encrypted with DPAPI for the current Windows user.
//!
//! The Credential Manager is not used because it limits each secret to 2560 bytes, less than
//! many OAuth tokens and private keys take.

use crate::{APP, BoxFuture, Error, Result, SecretKind, SecretStore};
use std::io;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

/// System keyring (DPAPI files in `%LOCALAPPDATA%`).
pub struct Keyring(PathBuf);

impl Keyring {
    pub async fn new() -> Result<Self> {
        let dirs = directories::ProjectDirs::from("io.github", "valenciaj", APP)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        Self::in_dir(&dirs.data_local_dir().join("secrets"))
    }

    fn in_dir(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        Ok(Self(dir.to_path_buf()))
    }

    fn path(&self, kind: &SecretKind) -> PathBuf {
        self.0.join(format!("{}.dpapi", name(kind)))
    }
}

/// Name of a secret, such as `account-password-7`.
fn name(kind: &SecretKind) -> String {
    let attributes = kind.attributes();
    // The first attribute is the application, which is already in the directory.
    attributes[1..].iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>().join("-")
}

fn blob(data: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    let len = u32::try_from(data.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    Ok(CRYPT_INTEGER_BLOB { cbData: len, pbData: data.as_ptr().cast_mut() })
}

/// Encrypts or decrypts `data`. The secret's name goes in as extra entropy, so that one file
/// cannot stand in for another.
fn dpapi(encrypt: bool, data: &[u8], name: &str) -> io::Result<Vec<u8>> {
    let input = blob(data)?;
    let entropy = blob(name.as_bytes())?;
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let (none, no_prompt) = (std::ptr::null(), std::ptr::null());
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: the input blobs point to slices that outlive the call and are only read; `out`
    // receives a buffer that is copied and then released with `LocalFree`, as documented.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(&input, none, &entropy, none.cast(), no_prompt, flags, &mut out)
        } else {
            let description = std::ptr::null_mut();
            CryptUnprotectData(
                &input,
                description,
                &entropy,
                none.cast(),
                no_prompt,
                flags,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}

impl SecretStore for Keyring {
    fn get<'a>(&'a self, kind: &'a SecretKind) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(async move {
            let encrypted = match std::fs::read(self.path(kind)) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            let secret = dpapi(false, &encrypted, &name(kind))?;
            String::from_utf8(secret).map(Some).map_err(|_| Error::NotUtf8)
        })
    }

    fn set<'a>(
        &'a self,
        kind: &'a SecretKind,
        _label: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let encrypted = dpapi(true, value.as_bytes(), &name(kind))?;
            // Written aside and renamed: losing the database key would lose the database.
            let path = self.path(kind);
            let tmp = path.with_extension("tmp");
            {
                use std::io::Write;
                let mut file = std::fs::File::create(&tmp)?;
                file.write_all(&encrypted)?;
                file.sync_all()?;
            }
            std::fs::rename(&tmp, &path)?;
            Ok(())
        })
    }

    fn delete<'a>(&'a self, kind: &'a SecretKind) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            match std::fs::remove_file(self.path(kind)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dpapi_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let k = Keyring::in_dir(&dir.path().join("secrets")).unwrap();
        let kind = SecretKind::OAuthTokens { account_id: 7 };
        k.delete(&kind).await.unwrap();
        assert_eq!(k.get(&kind).await.unwrap(), None);
        // Longer than what the Credential Manager accepts.
        let long = "ñ".repeat(5000);
        k.set(&kind, "test", "one").await.unwrap();
        k.set(&kind, "test", &long).await.unwrap();
        assert_eq!(k.get(&kind).await.unwrap(), Some(long));

        // Encrypted on disk, and tied to its name.
        k.set(&kind, "test", "visible").await.unwrap();
        let file = k.path(&kind);
        assert!(file.ends_with("oauth-tokens-7.dpapi"));
        let bytes = std::fs::read(&file).unwrap();
        assert!(!bytes.windows(7).any(|w| w == b"visible"));
        let other = SecretKind::OAuthTokens { account_id: 8 };
        std::fs::copy(&file, k.path(&other)).unwrap();
        assert!(k.get(&other).await.is_err());

        k.delete(&kind).await.unwrap();
        assert_eq!(k.get(&kind).await.unwrap(), None);
    }
}
