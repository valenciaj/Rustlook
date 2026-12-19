// SPDX-License-Identifier: GPL-3.0-or-later
//! S/MIME con OpenSSL: certificados (PKCS#12), firma separada, cifrado y descifrado.

use crate::{Error, Result, Verification};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkcs7::{Pkcs7, Pkcs7Flags};
use openssl::pkcs12::Pkcs12;
use openssl::pkey::{PKey, Private};
use openssl::stack::Stack;
use openssl::symm::Cipher;
use openssl::x509::X509;
use openssl::x509::store::X509StoreBuilder;

fn err(e: impl std::fmt::Display) -> Error {
    Error::Smime(e.to_string())
}

/// Lo que se enseña de un certificado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertInfo {
    /// SHA-256 del certificado en hexadecimal, en mayúsculas.
    pub fingerprint: String,
    pub subject: String,
    pub emails: Vec<String>,
    /// Caducidad, tal como la da OpenSSL.
    pub not_after: String,
}

/// Certificado propio con su clave privada, en PEM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub cert_pem: String,
    pub key_pem: String,
}

fn cert(pem: &str) -> Result<X509> {
    X509::from_pem(pem.as_bytes()).map_err(err)
}

fn key(pem: &str) -> Result<PKey<Private>> {
    PKey::private_key_from_pem(pem.as_bytes()).map_err(err)
}

fn subject_cn(c: &X509) -> String {
    c.subject_name()
        .entries_by_nid(Nid::COMMONNAME)
        .next()
        .and_then(|e| e.data().to_string().ok())
        .unwrap_or_default()
}

fn emails(c: &X509) -> Vec<String> {
    let mut out: Vec<String> = c
        .subject_alt_names()
        .map(|names| names.iter().filter_map(|n| n.email().map(|e| e.to_lowercase())).collect())
        .unwrap_or_default();
    for e in c.subject_name().entries_by_nid(Nid::PKCS9_EMAILADDRESS) {
        if let Ok(s) = e.data().to_string() {
            let s = s.to_lowercase();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

pub fn cert_info(pem: &str) -> Result<CertInfo> {
    let c = cert(pem)?;
    let fpr = c.digest(MessageDigest::sha256()).map_err(err)?;
    Ok(CertInfo {
        fingerprint: fpr.iter().map(|b| format!("{b:02X}")).collect(),
        subject: subject_cn(&c),
        emails: emails(&c),
        not_after: c.not_after().to_string(),
    })
}

/// Lee un `.p12`/`.pfx` (certificado y clave) con su contraseña.
pub fn import_pkcs12(der: &[u8], password: &str) -> Result<Identity> {
    let p = Pkcs12::from_der(der)
        .map_err(err)?
        .parse2(password)
        .map_err(|_| Error::Smime("contraseña incorrecta o archivo dañado".into()))?;
    let (Some(c), Some(k)) = (p.cert, p.pkey) else {
        return Err(Error::Smime("el archivo no trae certificado y clave".into()));
    };
    Ok(Identity {
        cert_pem: String::from_utf8(c.to_pem().map_err(err)?).unwrap_or_default(),
        key_pem: String::from_utf8(k.private_key_to_pem_pkcs8().map_err(err)?).unwrap_or_default(),
    })
}

/// Firma separada (`application/pkcs7-signature`, DER) de `data`.
pub fn sign_detached(id: &Identity, data: &[u8]) -> Result<Vec<u8>> {
    let certs = Stack::new().map_err(err)?;
    let (c, k) = (cert(&id.cert_pem)?, key(&id.key_pem)?);
    let p7 = Pkcs7::sign(&c, &k, &certs, data, Pkcs7Flags::DETACHED | Pkcs7Flags::BINARY)
        .map_err(err)?;
    p7.to_der().map_err(err)
}

/// Comprueba una firma separada. El certificado del firmante viene dentro; si su cadena
/// no llega a una autoridad del sistema, la firma vale pero el firmante no es de fiar.
pub fn verify_detached(signature_der: &[u8], data: &[u8]) -> Verification {
    let Ok(p7) = Pkcs7::from_der(signature_der) else {
        return Verification::Bad("firma ilegible".into());
    };
    let empty = Stack::new().expect("pila vacía");
    let Ok(signers) = p7.signers(&empty, Pkcs7Flags::empty()) else {
        return Verification::Bad("firma sin certificado".into());
    };
    let Some(signer) = signers.iter().next().map(|c| c.to_owned()) else {
        return Verification::Bad("firma sin certificado".into());
    };
    // 1) ¿El contenido es el firmado? (sin mirar la cadena)
    let store = X509StoreBuilder::new().expect("almacén").build();
    if p7
        .verify(&empty, &store, Some(data), None, Pkcs7Flags::NOVERIFY | Pkcs7Flags::BINARY)
        .is_err()
    {
        return Verification::Bad("el mensaje se ha modificado después de firmarlo".into());
    }
    // 2) ¿El firmante es de fiar? (autoridades del sistema)
    let mut b = X509StoreBuilder::new().expect("almacén");
    let _ = b.set_default_paths();
    let trusted = p7.verify(&empty, &b.build(), Some(data), None, Pkcs7Flags::BINARY).is_ok();
    if !trusted {
        return Verification::UnknownKey;
    }
    let name = emails(&signer).into_iter().next().unwrap_or_else(|| subject_cn(&signer));
    let fpr = signer
        .digest(MessageDigest::sha256())
        .map(|d| d.iter().map(|b| format!("{b:02X}")).collect())
        .unwrap_or_default();
    Verification::Good { signer: name, fingerprint: fpr }
}

/// Certificado del firmante de una firma, en PEM (para guardarlo y cifrarle después).
pub fn signer_cert(signature_der: &[u8]) -> Option<String> {
    let p7 = Pkcs7::from_der(signature_der).ok()?;
    let empty = Stack::new().ok()?;
    let c = p7.signers(&empty, Pkcs7Flags::empty()).ok()?.iter().next()?.to_owned();
    String::from_utf8(c.to_pem().ok()?).ok()
}

/// Cifra (`application/pkcs7-mime; smime-type=enveloped-data`, DER) con AES-256.
pub fn encrypt(recipients_pem: &[String], data: &[u8]) -> Result<Vec<u8>> {
    let mut certs = Stack::new().map_err(err)?;
    for pem in recipients_pem {
        certs.push(cert(pem)?).map_err(err)?;
    }
    Pkcs7::encrypt(&certs, data, Cipher::aes_256_cbc(), Pkcs7Flags::BINARY)
        .map_err(err)?
        .to_der()
        .map_err(err)
}

pub fn decrypt(id: &Identity, der: &[u8]) -> Result<Vec<u8>> {
    let p7 = Pkcs7::from_der(der).map_err(err)?;
    let (c, k) = (cert(&id.cert_pem)?, key(&id.key_pem)?);
    p7.decrypt(&k, &c, Pkcs7Flags::BINARY).map_err(|e| Error::Decrypt(e.to_string()))
}

/// Crea un certificado autofirmado (RSA 2048, SHA-256) para `email`. Sirve para
/// cifrar entre personas que se intercambian el certificado a mano; los clientes
/// lo mostrarán como «firmante no verificado».
pub fn self_signed(name: &str, email: &str, days: u32) -> Result<Identity> {
    use openssl::asn1::Asn1Time;
    use openssl::bn::BigNum;
    use openssl::rsa::Rsa;
    use openssl::x509::X509NameBuilder;
    use openssl::x509::extension::SubjectAlternativeName;
    let k = PKey::from_rsa(Rsa::generate(2048).map_err(err)?).map_err(err)?;
    let mut n = X509NameBuilder::new().map_err(err)?;
    n.append_entry_by_nid(Nid::COMMONNAME, name).map_err(err)?;
    let n = n.build();
    let mut b = X509::builder().map_err(err)?;
    b.set_version(2).map_err(err)?;
    let mut serial = BigNum::new().map_err(err)?;
    serial.rand(64, openssl::bn::MsbOption::MAYBE_ZERO, false).map_err(err)?;
    let serial = serial.to_asn1_integer().map_err(err)?;
    b.set_serial_number(&serial).map_err(err)?;
    b.set_subject_name(&n).map_err(err)?;
    b.set_issuer_name(&n).map_err(err)?;
    b.set_pubkey(&k).map_err(err)?;
    let (start, end) =
        (Asn1Time::days_from_now(0).map_err(err)?, Asn1Time::days_from_now(days).map_err(err)?);
    b.set_not_before(&start).map_err(err)?;
    b.set_not_after(&end).map_err(err)?;
    let san = SubjectAlternativeName::new()
        .email(email)
        .build(&b.x509v3_context(None, None))
        .map_err(err)?;
    b.append_extension(san).map_err(err)?;
    b.sign(&k, MessageDigest::sha256()).map_err(err)?;
    Ok(Identity {
        cert_pem: String::from_utf8(b.build().to_pem().map_err(err)?).unwrap_or_default(),
        key_pem: String::from_utf8(k.private_key_to_pem_pkcs8().map_err(err)?).unwrap_or_default(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Certificado autofirmado para pruebas.
    pub fn identity(name: &str, email: &str) -> Identity {
        self_signed(name, email, 30).unwrap()
    }

    #[test]
    fn sign_encrypt_pkcs12() {
        let ana = identity("Ana", "Ana@Example.org");
        let i = cert_info(&ana.cert_pem).unwrap();
        assert_eq!(
            (i.subject.as_str(), i.emails.as_slice()),
            ("Ana", &["ana@example.org".to_string()][..])
        );

        let data = b"Content-Type: text/plain\r\n\r\nHola\r\n";
        let sig = sign_detached(&ana, data).unwrap();
        // Autofirmado: la firma cuadra pero el firmante no es de fiar.
        assert_eq!(verify_detached(&sig, data), Verification::UnknownKey);
        assert!(matches!(verify_detached(&sig, b"otra"), Verification::Bad(_)));
        assert_eq!(signer_cert(&sig).as_deref(), Some(ana.cert_pem.as_str()));

        let luis = identity("Luis", "luis@example.org");
        let enc = encrypt(std::slice::from_ref(&luis.cert_pem), b"secreto").unwrap();
        assert_eq!(decrypt(&luis, &enc).unwrap(), b"secreto");
        assert!(matches!(decrypt(&ana, &enc), Err(Error::Decrypt(_))));

        // PKCS#12 de ida y vuelta.
        let p12 = Pkcs12::builder()
            .name("ana")
            .pkey(&key(&ana.key_pem).unwrap())
            .cert(&cert(&ana.cert_pem).unwrap())
            .build2("clave")
            .unwrap()
            .to_der()
            .unwrap();
        assert_eq!(import_pkcs12(&p12, "clave").unwrap().cert_pem, ana.cert_pem);
        assert!(import_pkcs12(&p12, "mala").is_err());
    }
}
