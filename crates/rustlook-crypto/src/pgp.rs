// SPDX-License-Identifier: GPL-3.0-or-later
//! OpenPGP with rpgp: keys, detached signature (PGP/MIME), encryption and decryption.

use crate::{Error, Result, Verification};
use pgp::composed::{
    ArmorOptions, Deserializable, DetachedSignature, EncryptionCaps, KeyType, Message,
    MessageBuilder, SecretKeyParamsBuilder, SignedPublicKey, SignedSecretKey, SubkeyParamsBuilder,
};
use pgp::crypto::ecc_curve::ECCCurve;
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::Signature;
use pgp::types::{KeyDetails, Password, SigningKey};
use rand::thread_rng;
use rustlook_i18n::{tr, trf};

fn err(e: impl std::fmt::Display) -> Error {
    Error::Pgp(e.to_string())
}

/// What is shown of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInfo {
    /// Fingerprint in hexadecimal, uppercase.
    pub fingerprint: String,
    pub user_ids: Vec<String>,
    /// Addresses taken from the user IDs (`Name <email>`), in lowercase.
    pub emails: Vec<String>,
    pub secret: bool,
}

/// Address of a user ID (`Ana <ana@example.org>` or just `ana@example.org`).
fn email_of(uid: &str) -> Option<String> {
    let e = match (uid.rfind('<'), uid.rfind('>')) {
        (Some(a), Some(b)) if a < b => &uid[a + 1..b],
        _ => uid,
    };
    e.contains('@').then(|| e.trim().to_lowercase())
}

fn users(details: &pgp::composed::SignedKeyDetails) -> Vec<String> {
    details.users.iter().filter_map(|u| u.id.as_str().map(str::to_string)).collect()
}

fn info(fpr: String, user_ids: Vec<String>, secret: bool) -> KeyInfo {
    let emails = user_ids.iter().filter_map(|u| email_of(u)).collect();
    KeyInfo { fingerprint: fpr.to_uppercase(), user_ids, emails, secret }
}

fn read_public(armored: &str) -> Result<SignedPublicKey> {
    let (k, _) = SignedPublicKey::from_string(armored).map_err(err)?;
    k.verify_bindings().map_err(err)?;
    Ok(k)
}

fn read_secret(armored: &str) -> Result<SignedSecretKey> {
    let (k, _) = SignedSecretKey::from_string(armored).map_err(err)?;
    k.verify_bindings().map_err(err)?;
    Ok(k)
}

/// Reads a key (public or private) in ASCII armor.
pub fn key_info(armored: &str) -> Result<KeyInfo> {
    if armored.contains("PRIVATE KEY BLOCK") {
        let k = read_secret(armored)?;
        Ok(info(k.fingerprint().to_string(), users(&k.details), true))
    } else {
        let k = read_public(armored)?;
        Ok(info(k.fingerprint().to_string(), users(&k.details), false))
    }
}

/// Public part of a private key.
pub fn public_of(secret_armored: &str) -> Result<String> {
    let k = read_secret(secret_armored)?;
    SignedPublicKey::from(k).to_armored_string(ArmorOptions::default()).map_err(err)
}

/// Creates an Ed25519 key (signing) with an X25519 subkey (encryption), compatible with
/// GnuPG. Returns the private one in ASCII armor.
pub fn generate(name: &str, email: &str) -> Result<String> {
    let uid = if name.trim().is_empty() {
        format!("<{}>", email.trim())
    } else {
        format!("{} <{}>", name.trim(), email.trim())
    };
    let mut enc = SubkeyParamsBuilder::default();
    enc.key_type(KeyType::ECDH(ECCCurve::Curve25519Legacy))
        .can_sign(false)
        .can_encrypt(EncryptionCaps::All)
        .can_authenticate(false);
    let mut params = SecretKeyParamsBuilder::default();
    params
        .key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .can_encrypt(EncryptionCaps::None)
        .primary_user_id(uid)
        // Without preferences, GnuPG assumes SHA-1 and 3DES when writing to us.
        .preferred_hash_algorithms(vec![HashAlgorithm::Sha512, HashAlgorithm::Sha256].into())
        .preferred_symmetric_algorithms(
            vec![SymmetricKeyAlgorithm::AES256, SymmetricKeyAlgorithm::AES128].into(),
        )
        .subkeys(vec![enc.build().map_err(err)?]);
    let key = params.build().map_err(err)?.generate(thread_rng()).map_err(err)?;
    key.to_armored_string(ArmorOptions::default()).map_err(err)
}

fn self_sigs_sign(sigs: &[Signature]) -> bool {
    sigs.iter().any(|s| s.key_flags().sign())
}

fn self_sigs_encrypt(sigs: &[Signature]) -> bool {
    sigs.iter().any(|s| {
        let f = s.key_flags();
        f.encrypt_comms() || f.encrypt_storage()
    })
}

/// The signing key: the primary if it can, otherwise the first signing subkey.
// rpgp accepts `&K` with `K: SigningKey` and `Box<&dyn SigningKey>` is one; `&dyn` is not.
#[allow(clippy::redundant_allocation)]
fn signer(k: &SignedSecretKey) -> Result<Box<&dyn SigningKey>> {
    let primary_sigs: Vec<Signature> = k
        .details
        .users
        .iter()
        .flat_map(|u| u.signatures.iter().cloned())
        .chain(k.details.direct_signatures.iter().cloned())
        .collect();
    if self_sigs_sign(&primary_sigs) {
        return Ok(Box::new(&k.primary_key as &dyn SigningKey));
    }
    k.secret_subkeys
        .iter()
        .find(|s| self_sigs_sign(&s.signatures))
        .map(|s| Box::new(&s.key as &dyn SigningKey))
        .ok_or_else(|| Error::Pgp(tr("the key cannot sign").into()))
}

/// Detached signature (`application/pgp-signature`) of `data`, in ASCII armor.
pub fn sign_detached(secret_armored: &str, passphrase: &str, data: &[u8]) -> Result<String> {
    let k = read_secret(secret_armored)?;
    let s = signer(&k)?;
    let sig = DetachedSignature::sign_binary_data(
        thread_rng(),
        &s,
        &Password::from(passphrase),
        HashAlgorithm::Sha256,
        data,
    )
    .map_err(err)?;
    sig.to_armored_string(ArmorOptions::default()).map_err(err)
}

/// Checks a detached signature with the known public keys.
pub fn verify_detached(known: &[String], data: &[u8], signature: &str) -> Verification {
    let Ok((sig, _)) = DetachedSignature::from_string(signature) else {
        return Verification::Bad(tr("unreadable signature").into());
    };
    for armored in known {
        let Ok(k) = read_public(armored) else { continue };
        let ok = sig.verify(&k.primary_key, data).is_ok()
            || k.public_subkeys.iter().any(|s| sig.verify(&s.key, data).is_ok());
        if ok {
            return Verification::Good {
                signer: users(&k.details).into_iter().next().unwrap_or_default(),
                fingerprint: k.fingerprint().to_string().to_uppercase(),
            };
        }
        // It is from this key but does not match: the content has been changed.
        let ids: Vec<_> = std::iter::once(k.primary_key.legacy_key_id())
            .chain(k.public_subkeys.iter().map(|s| s.key.legacy_key_id()))
            .collect();
        if sig.signature.issuer_key_id().iter().any(|i| ids.contains(i)) {
            return Verification::Bad(tr("the message was modified after signing").into());
        }
    }
    Verification::UnknownKey
}

/// Encrypts to the recipients (and to oneself, if passed in `recipients`) and, if `signer` is
/// given, signs inside. Returns the message in ASCII armor.
pub fn encrypt(
    recipients: &[String],
    signer_key: Option<(&str, &str)>,
    data: &[u8],
) -> Result<String> {
    let keys: Vec<SignedPublicKey> =
        recipients.iter().map(|a| read_public(a)).collect::<Result<_>>()?;
    let signing = signer_key.map(|(a, _)| read_secret(a)).transpose()?;
    let mut b = MessageBuilder::from_bytes("", data.to_vec())
        .seipd_v1(thread_rng(), SymmetricKeyAlgorithm::AES256);
    for k in &keys {
        let sub = k
            .public_subkeys
            .iter()
            .find(|s| self_sigs_encrypt(&s.signatures))
            .ok_or_else(|| Error::Pgp(trf!("the key {} cannot encrypt", k.fingerprint())))?;
        b.encrypt_to_key(thread_rng(), sub).map_err(err)?;
    }
    let signer_box = match &signing {
        Some(k) => Some(signer(k)?),
        None => None,
    };
    if let (Some(s), Some((_, pw))) = (&signer_box, signer_key) {
        b.sign(**s, Password::from(pw), HashAlgorithm::Sha256);
    }
    b.to_armored_string(thread_rng(), ArmorOptions::default()).map_err(err)
}

/// Result of decrypting: the content and, if it was signed inside, the signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decrypted {
    pub data: Vec<u8>,
    pub signature: Option<Verification>,
}

/// Decrypts with the private key and checks the inner signature with the known public ones.
pub fn decrypt(
    secret_armored: &str,
    passphrase: &str,
    known: &[String],
    armored: &str,
) -> Result<Decrypted> {
    let k = read_secret(secret_armored)?;
    let (msg, _) = Message::from_string(armored).map_err(err)?;
    let mut msg =
        msg.decrypt(&Password::from(passphrase), &k).map_err(|e| Error::Decrypt(e.to_string()))?;
    if msg.is_compressed() {
        msg = msg.decompress().map_err(err)?;
    }
    let signed = msg.is_signed();
    let data = msg.as_data_vec().map_err(err)?;
    let signature = signed.then(|| {
        for armored in known {
            let Ok(pk) = read_public(armored) else { continue };
            let ok = msg.verify(&pk.primary_key).is_ok()
                || pk.public_subkeys.iter().any(|s| msg.verify(&s.key).is_ok());
            if ok {
                return Verification::Good {
                    signer: users(&pk.details).into_iter().next().unwrap_or_default(),
                    fingerprint: pk.fingerprint().to_string().to_uppercase(),
                };
            }
        }
        Verification::UnknownKey
    });
    Ok(Decrypted { data, signature })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_sign_encrypt() {
        let ana = generate("Ana", "ana@example.org").unwrap();
        let luis = generate("", "luis@example.org").unwrap();
        let ana_pub = public_of(&ana).unwrap();
        let luis_pub = public_of(&luis).unwrap();
        let i = key_info(&ana).unwrap();
        assert!(i.secret);
        assert_eq!(
            (i.user_ids.as_slice(), i.emails.as_slice()),
            (&["Ana <ana@example.org>".to_string()][..], &["ana@example.org".to_string()][..])
        );
        let p = key_info(&ana_pub).unwrap();
        assert!(!p.secret && p.fingerprint == i.fingerprint && p.fingerprint.len() == 40);
        assert!(key_info("basura").is_err());

        // Detached signature.
        let data = b"Content-Type: text/plain\r\n\r\nHola\r\n";
        let sig = sign_detached(&ana, "", data).unwrap();
        assert!(sig.contains("BEGIN PGP SIGNATURE"));
        match verify_detached(&[luis_pub.clone(), ana_pub.clone()], data, &sig) {
            Verification::Good { signer, fingerprint } => {
                assert_eq!(
                    (signer.as_str(), fingerprint.as_str()),
                    ("Ana <ana@example.org>", i.fingerprint.as_str())
                );
            }
            v => panic!("{v:?}"),
        }
        assert!(matches!(
            verify_detached(std::slice::from_ref(&ana_pub), b"otra cosa", &sig),
            Verification::Bad(_)
        ));
        assert_eq!(
            verify_detached(std::slice::from_ref(&luis_pub), data, &sig),
            Verification::UnknownKey
        );

        // Encrypted and signed for Luis (and Ana); Luis reads it and sees Ana's signature.
        let enc =
            encrypt(&[luis_pub.clone(), ana_pub.clone()], Some((&ana, "")), b"secreto").unwrap();
        assert!(enc.contains("BEGIN PGP MESSAGE"));
        let d = decrypt(&luis, "", std::slice::from_ref(&ana_pub), &enc).unwrap();
        assert_eq!(d.data, b"secreto");
        assert!(matches!(d.signature, Some(Verification::Good { .. })));
        let d = decrypt(&ana, "", &[], &enc).unwrap();
        assert_eq!(d.signature, Some(Verification::UnknownKey));
        // Without a signature.
        let enc = encrypt(&[luis_pub], None, b"x").unwrap();
        assert_eq!(decrypt(&luis, "", &[], &enc).unwrap().signature, None);
        assert!(matches!(decrypt(&ana, "", &[], &enc), Err(Error::Decrypt(_))));
    }
}
