// SPDX-License-Identifier: GPL-3.0-or-later
//! OpenPGP keys and S/MIME certificates: create, import, delete, and use them when sending
//! and reading.

use crate::{Error, Result, Service};
use rustlook_core::{
    Address, CryptoKey, CryptoMethod, OpenedMessage, OutgoingMessage, Protection, SignatureStatus,
};
use rustlook_crypto::{Verification, pgp, smime};
use rustlook_i18n::{tr, trf};
use rustlook_mail::secure::{self, ReadKeys, SecureKeys, Signer};
use rustlook_secrets::SecretKind;
use rustlook_store::NewCryptoKey;
use serde::{Deserialize, Serialize};

/// Secret part stored in the keyring.
#[derive(Default, Serialize, Deserialize)]
struct StoredSecret {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pgp_secret: Option<String>,
    #[serde(default)]
    passphrase: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    smime_key: Option<String>,
}

fn invalid(m: impl Into<String>) -> Error {
    Error::Action(m.into())
}

fn crypto(e: rustlook_crypto::Error) -> Error {
    invalid(e.to_string())
}

/// Own key ready to sign or decrypt.
enum Own {
    Pgp { secret: String, passphrase: String },
    Smime(smime::Identity),
}

/// OpenSSL date ("Dec 18 12:00:00 2027 GMT") to RFC 3339.
fn openssl_date(s: &str) -> Option<String> {
    let s = s.trim().trim_end_matches(" GMT");
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    chrono::NaiveDateTime::parse_from_str(&s, "%b %d %H:%M:%S %Y")
        .ok()
        .map(|d| d.and_utc().to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

impl Service {
    async fn save_key(&self, k: NewCryptoKey, secret: Option<StoredSecret>) -> Result<CryptoKey> {
        let existed = self
            .store()
            .crypto_keys()?
            .into_iter()
            .any(|x| x.method == k.method && x.fingerprint == k.fingerprint);
        let saved = self.store().add_crypto_key(&k)?;
        if let Some(secret) = secret {
            let kind = SecretKind::CryptoSecret { key_id: saved.id };
            let label = trf!("Rustlook: key for {}", saved.label);
            let json = serde_json::to_string(&secret).expect("JSON");
            if let Err(e) = self.secrets.set(&kind, &label, &json).await {
                if !existed {
                    let _ = self.store().delete_crypto_key(saved.id);
                }
                return Err(e.into());
            }
        }
        Ok(saved)
    }

    /// Creates a new OpenPGP key (Ed25519 + Curve25519) for an address. The secret part goes to
    /// the keyring, without a separate passphrase.
    pub async fn generate_pgp_key(&self, name: &str, email: &str) -> Result<CryptoKey> {
        if !email.contains('@') {
            return Err(invalid(tr("invalid address")));
        }
        let secret = pgp::generate(name.trim(), email.trim()).map_err(crypto)?;
        self.import_pgp(&secret, "").await
    }

    /// Creates a self-signed S/MIME certificate (valid for 2 years). It works with whoever
    /// accepts the certificate by hand; for everyone else, one from an authority is needed.
    pub async fn generate_smime_cert(&self, name: &str, email: &str) -> Result<CryptoKey> {
        if !email.contains('@') {
            return Err(invalid(tr("invalid address")));
        }
        let id = smime::self_signed(name.trim(), email.trim(), 730).map_err(crypto)?;
        self.import_smime_identity(id).await
    }

    async fn import_pgp(&self, armored: &str, passphrase: &str) -> Result<CryptoKey> {
        let info = pgp::key_info(armored).map_err(crypto)?;
        let (public, secret) = if info.secret {
            // Check the passphrase before storing it.
            pgp::sign_detached(armored, passphrase, b"rustlook")
                .map_err(|_| invalid(tr("the passphrase is not correct")))?;
            let secret = StoredSecret {
                pgp_secret: Some(armored.to_string()),
                passphrase: passphrase.to_string(),
                ..Default::default()
            };
            (pgp::public_of(armored).map_err(crypto)?, Some(secret))
        } else {
            (armored.to_string(), None)
        };
        let k = NewCryptoKey {
            method: CryptoMethod::Pgp,
            fingerprint: info.fingerprint,
            label: info.user_ids.first().cloned().unwrap_or_else(|| tr("OpenPGP key").into()),
            emails: info.emails,
            public,
            has_secret: info.secret,
            expires_at: None,
        };
        self.save_key(k, secret).await
    }

    async fn import_smime_identity(&self, id: smime::Identity) -> Result<CryptoKey> {
        let info = smime::cert_info(&id.cert_pem).map_err(crypto)?;
        let k = NewCryptoKey {
            method: CryptoMethod::Smime,
            fingerprint: info.fingerprint,
            label: info.subject,
            emails: info.emails,
            public: id.cert_pem.clone(),
            has_secret: true,
            expires_at: openssl_date(&info.not_after),
        };
        let secret = StoredSecret { smime_key: Some(id.key_pem), ..Default::default() };
        self.save_key(k, Some(secret)).await
    }

    async fn import_smime_cert(&self, pem: &str) -> Result<CryptoKey> {
        let info = smime::cert_info(pem).map_err(crypto)?;
        let k = NewCryptoKey {
            method: CryptoMethod::Smime,
            fingerprint: info.fingerprint,
            label: info.subject,
            emails: info.emails,
            public: pem.to_string(),
            has_secret: false,
            expires_at: openssl_date(&info.not_after),
        };
        self.save_key(k, None).await
    }

    /// Imports a key or certificate: OpenPGP (public or secret, armored), PEM certificate (with
    /// or without private key) or PKCS#12 (`.p12`/`.pfx`). `password` is the passphrase of the
    /// OpenPGP key or the PKCS#12 password.
    pub async fn import_crypto_key(&self, data: &[u8], password: &str) -> Result<CryptoKey> {
        let text = std::str::from_utf8(data).unwrap_or_default();
        if text.contains("-----BEGIN PGP PRIVATE KEY BLOCK-----")
            || text.contains("-----BEGIN PGP PUBLIC KEY BLOCK-----")
        {
            return self.import_pgp(text, password).await;
        }
        if text.contains("-----BEGIN CERTIFICATE-----") {
            let cert_start = text.find("-----BEGIN CERTIFICATE-----").unwrap_or(0);
            let cert_end = text[cert_start..]
                .find("-----END CERTIFICATE-----")
                .map(|i| cert_start + i + "-----END CERTIFICATE-----".len())
                .unwrap_or(text.len());
            let cert_pem = format!("{}\n", &text[cert_start..cert_end]);
            if let Some(start) = text.find("-----BEGIN PRIVATE KEY-----") {
                let end = text[start..]
                    .find("-----END PRIVATE KEY-----")
                    .map(|i| start + i + "-----END PRIVATE KEY-----".len())
                    .unwrap_or(text.len());
                let key_pem = format!("{}\n", &text[start..end]);
                return self.import_smime_identity(smime::Identity { cert_pem, key_pem }).await;
            }
            return self.import_smime_cert(&cert_pem).await;
        }
        match smime::import_pkcs12(data, password) {
            Ok(id) => self.import_smime_identity(id).await,
            Err(_) if text.is_empty() || !text.is_ascii() => {
                Err(invalid(tr("could not open the .p12/.pfx file (wrong password?)")))
            }
            Err(_) => Err(invalid(tr("the file is neither an OpenPGP key nor a certificate"))),
        }
    }

    /// Deletes a key and, if it is our own, its secret part from the keyring.
    pub async fn delete_crypto_key(&self, id: i64) -> Result<()> {
        let key = self.store().crypto_key(id)?;
        self.store().delete_crypto_key(id)?;
        if key.has_secret {
            self.secrets.delete(&SecretKind::CryptoSecret { key_id: id }).await?;
        }
        Ok(())
    }

    async fn own_key(&self, id: i64) -> Result<Own> {
        let key = self.store().crypto_key(id)?;
        let json =
            self.secrets.get(&SecretKind::CryptoSecret { key_id: id }).await?.ok_or_else(|| {
                invalid(trf!("the secret key for {} is missing from the keyring", key.label))
            })?;
        let s: StoredSecret = serde_json::from_str(&json)
            .map_err(|e| invalid(trf!("damaged secret key: {e}", e = e)))?;
        match (key.method, s.pgp_secret, s.smime_key) {
            (CryptoMethod::Pgp, Some(secret), _) => {
                Ok(Own::Pgp { secret, passphrase: s.passphrase })
            }
            (CryptoMethod::Smime, _, Some(key_pem)) => {
                Ok(Own::Smime(smime::Identity { cert_pem: key.public, key_pem }))
            }
            _ => Err(invalid(tr("damaged secret key"))),
        }
    }

    /// Recipient addresses without a key to encrypt with `method`.
    pub fn missing_keys(
        &self,
        method: CryptoMethod,
        recipients: &[Address],
    ) -> Result<Vec<String>> {
        let mut missing = Vec::new();
        for a in recipients {
            if self.store().crypto_keys_for(method, &a.email)?.is_empty() {
                missing.push(a.email.clone());
            }
        }
        Ok(missing)
    }

    /// Builds the signed or encrypted message according to `out.security`.
    pub(crate) async fn build_secure(
        &self,
        account: &rustlook_core::Account,
        from: &Address,
        out: &OutgoingMessage,
    ) -> Result<rustlook_mail::smtp::Message> {
        let req = out.security;
        let settings = self.store().account_crypto(account.id)?;
        let own_id = match req.method {
            CryptoMethod::Pgp => settings.pgp_key_id,
            CryptoMethod::Smime => settings.smime_key_id,
        };
        let own = match own_id {
            Some(id) => Some(self.own_key(id).await?),
            None if req.sign || req.encrypt => {
                return Err(invalid(trf!(
                    "the account {} has no {} key: create or choose one in Preferences → \
                        Encryption",
                    account.email,
                    if req.method == CryptoMethod::Pgp { "OpenPGP" } else { "S/MIME" }
                )));
            }
            None => None,
        };
        let mut recipients = Vec::new();
        if req.encrypt {
            let all: Vec<Address> = out.to.iter().chain(&out.cc).chain(&out.bcc).cloned().collect();
            let missing = self.missing_keys(req.method, &all)?;
            if !missing.is_empty() {
                return Err(invalid(trf!(
                    "cannot encrypt: the key for {} is missing",
                    missing.join(", ")
                )));
            }
            for a in &all {
                let k = self.store().crypto_keys_for(req.method, &a.email)?;
                recipients.push(k[0].public.clone());
            }
            // For ourselves too: that way the copy in Sent can be read.
            if let Some(id) = own_id {
                recipients.push(self.store().crypto_key(id)?.public);
            }
        }
        let signer = match (&own, req.sign) {
            (Some(Own::Pgp { secret, passphrase }), true) => {
                Some(Signer::Pgp { secret, passphrase })
            }
            (Some(Own::Smime(id)), true) => Some(Signer::Smime(id)),
            _ => None,
        };
        let keys = SecureKeys { signer, recipients };
        Ok(rustlook_mail::smtp::build_secure(from, out, &keys)?)
    }

    /// Keys to open messages: all our own and the known public ones.
    async fn read_keys(&self) -> Result<ReadKeys> {
        let mut keys = ReadKeys::default();
        let all = self.store().crypto_keys()?;
        for k in &all {
            if k.method == CryptoMethod::Pgp {
                keys.pgp_known.push(k.public.clone());
            }
            if !k.has_secret {
                continue;
            }
            match self.own_key(k.id).await {
                Ok(Own::Pgp { secret, passphrase }) => keys.pgp_secrets.push((secret, passphrase)),
                Ok(Own::Smime(id)) => keys.smime.push(id),
                Err(e) => tracing::warn!(error = %e, key = k.id, "own key not available"),
            }
        }
        Ok(keys)
    }

    /// If the message is signed or encrypted, opens it. `None` if it is a normal message. If it
    /// cannot be decrypted, returns the protection with `error` and no body.
    pub async fn open_protected(&self, message_id: i64) -> Result<Option<OpenedMessage>> {
        let Some(raw) = self.store().message_raw(message_id)? else { return Ok(None) };
        let Some((method, encrypted)) = secure::detect(&raw) else { return Ok(None) };
        let keys = self.read_keys().await?;
        let opened = match secure::open(&raw, &keys) {
            Some(Ok(o)) => o,
            Some(Err(e)) => {
                return Ok(Some(OpenedMessage {
                    protection: Protection {
                        method,
                        encrypted,
                        signature: None,
                        error: Some(e.to_string()),
                    },
                    text: None,
                    html: None,
                    attachments: vec![],
                }));
            }
            None => return Ok(None),
        };
        // The certificate of whoever signs with S/MIME is stored so we can encrypt to them.
        if let Some(pem) = &opened.signer_cert
            && let Err(e) = self.import_smime_cert(pem).await
        {
            tracing::debug!(error = %e, "the signer's certificate was not saved");
        }
        let parsed =
            rustlook_mail::parse::parse_message(0, Default::default(), 0, None, &opened.raw);
        let signature = opened.protection.signature.map(|v| match v {
            Verification::Good { signer, fingerprint } => {
                SignatureStatus::Good { signer, fingerprint }
            }
            Verification::UnknownKey => SignatureStatus::Unknown,
            Verification::Bad(reason) => SignatureStatus::Bad { reason },
        });
        Ok(Some(OpenedMessage {
            protection: Protection {
                method: opened.protection.method,
                encrypted: opened.protection.encrypted,
                signature,
                error: None,
            },
            text: parsed.body_text,
            html: parsed.body_html,
            attachments: parsed.attachments,
        }))
    }
}

#[cfg(test)]
#[path = "crypto_tests.rs"]
mod tests;
