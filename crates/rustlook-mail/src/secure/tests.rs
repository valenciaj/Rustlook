use super::*;
use crate::smtp;
use rustlook_core::{Address, AttachmentData, OutgoingMessage};
use rustlook_crypto::Verification;

fn msg(sign: bool, encrypt: bool, method: CryptoMethod, attach: bool) -> OutgoingMessage {
    OutgoingMessage {
        to: vec![Address { name: None, email: "luis@example.com".into() }],
        subject: "Secreto".into(),
        // Trailing space on a line and "From " at the start: what breaks signatures.
        body_text: "Hola Luis, \nFrom here: ñandú.\n".into(),
        attachments: if attach {
            vec![AttachmentData {
                filename: Some("a.bin".into()),
                content_type: "application/octet-stream".into(),
                content_id: None,
                data: vec![0, 1, 2, 255],
            }]
        } else {
            vec![]
        },
        security: SecurityRequest { sign, encrypt, method },
        ..Default::default()
    }
}

fn from() -> Address {
    Address { name: Some("Ana".into()), email: "ana@example.com".into() }
}

fn body_of(raw: &[u8]) -> String {
    let m = mail_parser::MessageParser::default().parse(raw).unwrap();
    m.body_text(0).unwrap().into_owned()
}

#[test]
fn pgp_signed_and_encrypted_roundtrip() {
    let ana = pgp::generate("Ana", "ana@example.com").unwrap();
    let luis = pgp::generate("Luis", "luis@example.com").unwrap();
    let (ana_pub, luis_pub) = (pgp::public_of(&ana).unwrap(), pgp::public_of(&luis).unwrap());
    let reader = ReadKeys {
        pgp_secrets: vec![(luis.clone(), String::new())],
        pgp_known: vec![ana_pub.clone()],
        smime: vec![],
    };
    for (sign, encrypt, attach) in
        [(true, false, false), (true, false, true), (true, true, true), (false, true, false)]
    {
        let keys = SecureKeys {
            signer: Some(Signer::Pgp { secret: &ana, passphrase: "" }),
            recipients: vec![luis_pub.clone(), ana_pub.clone()],
        };
        let raw =
            smtp::build_secure(&from(), &msg(sign, encrypt, CryptoMethod::Pgp, attach), &keys)
                .unwrap()
                .formatted();
        assert_eq!(detect(&raw), Some((CryptoMethod::Pgp, encrypt)), "{sign} {encrypt}");
        // In the list, neither the signature nor the wrapper count as attachments.
        let listed = crate::parse::parse_message(1, Default::default(), 0, None, &raw);
        assert_eq!(listed.attachments.len(), usize::from(attach && !encrypt));
        let opened = open(&raw, &reader).unwrap().unwrap();
        assert_eq!(opened.protection.encrypted, encrypt);
        if sign {
            assert!(
                matches!(opened.protection.signature, Some(Verification::Good { .. })),
                "{:?}",
                opened.protection.signature
            );
        } else {
            assert_eq!(opened.protection.signature, None);
        }
        assert_eq!(
            body_of(&opened.raw).replace("\r\n", "\n").trim_end(),
            "Hola Luis, \nFrom here: ñandú."
        );
        let parsed = mail_parser::MessageParser::default().parse(&opened.raw).unwrap();
        assert_eq!(parsed.subject(), Some("Secreto"));
        assert_eq!(parsed.attachment_count(), usize::from(attach));
        // Without Luis's key it cannot be read.
        if encrypt {
            let other = ReadKeys {
                pgp_secrets: vec![(pgp::generate("X", "x@example.com").unwrap(), String::new())],
                ..Default::default()
            };
            assert!(open(&raw, &other).unwrap().is_err());
        }
    }
}

#[test]
fn pgp_tampered_signature_is_bad() {
    let ana = pgp::generate("Ana", "ana@example.com").unwrap();
    let keys = SecureKeys {
        signer: Some(Signer::Pgp { secret: &ana, passphrase: "" }),
        recipients: vec![],
    };
    let raw = smtp::build_secure(&from(), &msg(true, false, CryptoMethod::Pgp, false), &keys)
        .unwrap()
        .formatted();
    let tampered = String::from_utf8(raw).unwrap().replace("Hola Luis", "Hola Juan");
    let reader = ReadKeys { pgp_known: vec![pgp::public_of(&ana).unwrap()], ..Default::default() };
    let opened = open(tampered.as_bytes(), &reader).unwrap().unwrap();
    assert!(matches!(opened.protection.signature, Some(Verification::Bad(_))));
    // Without Ana's public key: unknown signer.
    let opened = open(tampered.as_bytes(), &ReadKeys::default()).unwrap().unwrap();
    assert_eq!(opened.protection.signature, Some(Verification::UnknownKey));
}

#[test]
fn smime_signed_and_encrypted_roundtrip() {
    let ana = smime::self_signed("Ana", "ana@example.com", 30).unwrap();
    let luis = smime::self_signed("Luis", "luis@example.com", 30).unwrap();
    let reader = ReadKeys { smime: vec![luis.clone()], ..Default::default() };
    for (sign, encrypt) in [(true, false), (true, true), (false, true)] {
        let keys = SecureKeys {
            signer: Some(Signer::Smime(&ana)),
            recipients: vec![luis.cert_pem.clone(), ana.cert_pem.clone()],
        };
        let raw =
            smtp::build_secure(&from(), &msg(sign, encrypt, CryptoMethod::Smime, true), &keys)
                .unwrap()
                .formatted();
        assert_eq!(detect(&raw), Some((CryptoMethod::Smime, encrypt)));
        let opened = open(&raw, &reader).unwrap().unwrap();
        assert_eq!(opened.protection.encrypted, encrypt);
        if sign {
            // Self-signed: the signature matches but the signer is not from an authority.
            assert_eq!(opened.protection.signature, Some(Verification::UnknownKey));
            assert_eq!(opened.signer_cert.as_deref(), Some(ana.cert_pem.as_str()));
        }
        assert_eq!(
            body_of(&opened.raw).replace("\r\n", "\n").trim_end(),
            "Hola Luis, \nFrom here: ñandú."
        );
    }
}

#[test]
fn smime_tampered_is_bad() {
    let ana = smime::self_signed("Ana", "ana@example.com", 30).unwrap();
    let keys = SecureKeys { signer: Some(Signer::Smime(&ana)), recipients: vec![] };
    let raw = smtp::build_secure(&from(), &msg(true, false, CryptoMethod::Smime, false), &keys)
        .unwrap()
        .formatted();
    let tampered = String::from_utf8(raw).unwrap().replace("Hola Luis", "Hola Juan");
    let opened = open(tampered.as_bytes(), &ReadKeys::default()).unwrap().unwrap();
    assert!(matches!(opened.protection.signature, Some(Verification::Bad(_))));
}

#[test]
fn plain_and_missing_keys() {
    let raw =
        smtp::build(&from(), &msg(false, false, CryptoMethod::Pgp, false)).unwrap().formatted();
    assert_eq!(detect(&raw), None);
    assert!(open(&raw, &ReadKeys::default()).is_none());
    let err = smtp::build_secure(
        &from(),
        &msg(false, true, CryptoMethod::Pgp, false),
        &SecureKeys::default(),
    );
    assert!(err.is_err());
    let err = smtp::build_secure(
        &from(),
        &msg(true, false, CryptoMethod::Pgp, false),
        &SecureKeys::default(),
    );
    assert!(err.is_err());
}
