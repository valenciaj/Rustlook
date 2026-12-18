// SPDX-License-Identifier: GPL-3.0-or-later
//! Claves OpenPGP y certificados S/MIME: crear, importar, borrar, y usarlos al
//! enviar y al leer.

use crate::{Error, Result, Service};
use rustlook_core::{
    Address, CryptoKey, CryptoMethod, OpenedMessage, OutgoingMessage, Protection, SignatureStatus,
};
use rustlook_crypto::{Verification, pgp, smime};
use rustlook_mail::secure::{self, ReadKeys, SecureKeys, Signer};
use rustlook_secrets::SecretKind;
use rustlook_store::NewCryptoKey;
use serde::{Deserialize, Serialize};

/// Parte secreta guardada en el llavero.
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
    Error::Invalid(rustlook_core::Error::Invalid(m.into()))
}

fn crypto(e: rustlook_crypto::Error) -> Error {
    invalid(e.to_string())
}

/// Clave propia lista para firmar o descifrar.
enum Own {
    Pgp { secret: String, passphrase: String },
    Smime(smime::Identity),
}

/// Fecha de OpenSSL («Dec 18 12:00:00 2027 GMT») a RFC 3339.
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
            let label = format!("Rustlook: clave de {}", saved.label);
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

    /// Crea una clave OpenPGP nueva (Ed25519 + Curve25519) para una dirección.
    /// La parte secreta va al llavero, sin frase de paso aparte.
    pub async fn generate_pgp_key(&self, name: &str, email: &str) -> Result<CryptoKey> {
        if !email.contains('@') {
            return Err(invalid("dirección no válida"));
        }
        let secret = pgp::generate(name.trim(), email.trim()).map_err(crypto)?;
        self.import_pgp(&secret, "").await
    }

    /// Crea un certificado S/MIME autofirmado (válido 2 años). Sirve con quien
    /// acepte el certificado a mano; para el resto hace falta uno de una autoridad.
    pub async fn generate_smime_cert(&self, name: &str, email: &str) -> Result<CryptoKey> {
        if !email.contains('@') {
            return Err(invalid("dirección no válida"));
        }
        let id = smime::self_signed(name.trim(), email.trim(), 730).map_err(crypto)?;
        self.import_smime_identity(id).await
    }

    async fn import_pgp(&self, armored: &str, passphrase: &str) -> Result<CryptoKey> {
        let info = pgp::key_info(armored).map_err(crypto)?;
        let (public, secret) = if info.secret {
            // Comprobar la frase de paso antes de guardarla.
            pgp::sign_detached(armored, passphrase, b"rustlook")
                .map_err(|_| invalid("la frase de paso no es correcta"))?;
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
            label: info.user_ids.first().cloned().unwrap_or_else(|| "Clave OpenPGP".into()),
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

    /// Importa una clave o certificado: OpenPGP (pública o secreta, en armadura),
    /// certificado PEM (con o sin clave privada) o PKCS#12 (`.p12`/`.pfx`).
    /// `password` es la frase de paso de la clave OpenPGP o la contraseña del PKCS#12.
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
                Err(invalid("no se pudo abrir el archivo .p12/.pfx (¿contraseña incorrecta?)"))
            }
            Err(_) => Err(invalid("el archivo no es una clave OpenPGP ni un certificado")),
        }
    }

    /// Borra una clave y, si es propia, su parte secreta del llavero.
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
                invalid(format!("falta en el llavero la clave secreta de {}", key.label))
            })?;
        let s: StoredSecret = serde_json::from_str(&json)
            .map_err(|e| invalid(format!("clave secreta dañada: {e}")))?;
        match (key.method, s.pgp_secret, s.smime_key) {
            (CryptoMethod::Pgp, Some(secret), _) => {
                Ok(Own::Pgp { secret, passphrase: s.passphrase })
            }
            (CryptoMethod::Smime, _, Some(key_pem)) => {
                Ok(Own::Smime(smime::Identity { cert_pem: key.public, key_pem }))
            }
            _ => Err(invalid("clave secreta dañada")),
        }
    }

    /// Direcciones de los destinatarios sin clave para cifrar con `method`.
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

    /// Construye el mensaje firmado o cifrado según `out.security`.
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
                return Err(invalid(format!(
                    "la cuenta {} no tiene clave {}: créala o elígela en Preferencias → Cifrado",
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
                return Err(invalid(format!(
                    "no se puede cifrar: falta la clave de {}",
                    missing.join(", ")
                )));
            }
            for a in &all {
                let k = self.store().crypto_keys_for(req.method, &a.email)?;
                recipients.push(k[0].public.clone());
            }
            // También para nosotros: así se puede leer la copia de Enviados.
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

    /// Claves para abrir mensajes: todas las propias y las públicas conocidas.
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
                Err(e) => tracing::warn!(error = %e, key = k.id, "clave propia no disponible"),
            }
        }
        Ok(keys)
    }

    /// Si el mensaje viene firmado o cifrado, lo abre. `None` si es un mensaje normal.
    /// Si no se puede descifrar, devuelve la protección con `error` y sin cuerpo.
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
        // El certificado de quien firma con S/MIME se guarda para poder cifrarle.
        if let Some(pem) = &opened.signer_cert
            && let Err(e) = self.import_smime_cert(pem).await
        {
            tracing::debug!(error = %e, "no se guardó el certificado del firmante");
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
