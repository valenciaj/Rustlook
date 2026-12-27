use super::*;
use rustlook_core::{
    AccountCrypto, FolderRole, NewAccount, Security, SecurityRequest, ServerConfig,
};
use rustlook_secrets::MemorySecrets;
use std::sync::Arc;

async fn person(name: &str, email: &str) -> (Service, i64) {
    let s = ServerConfig {
        host: "mail.example.com".into(),
        port: 993,
        security: Security::Tls,
        username: email.into(),
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let acc = svc
        .add_account(
            &NewAccount {
                auth: Default::default(),
                display_name: name.into(),
                email: email.into(),
                imap: s.clone(),
                smtp: s,
                jmap: None,
            },
            "pw",
        )
        .await
        .unwrap();
    (svc, acc.id)
}

fn addr(e: &str) -> Address {
    Address { name: None, email: e.into() }
}

/// Delivers `raw` to the inbox of `svc` and returns the message id.
fn deliver(svc: &Service, account: i64, raw: &[u8]) -> i64 {
    let mut store = svc.store();
    let inbox = store.upsert_folder(account, "INBOX", "Entrada", Some(FolderRole::Inbox)).unwrap();
    let n = store.messages(inbox, 1000, 0).unwrap().len() as u32 + 1;
    let m = rustlook_mail::parse::parse_message(n, Default::default(), raw.len() as i64, None, raw);
    store.upsert_message(inbox, &m).unwrap()
}

#[tokio::test]
async fn pgp_and_smime_between_two_people() {
    let (ana, ana_acc) = person("Ana", "ana@example.com").await;
    let (luis, luis_acc) = person("Luis", "luis@example.com").await;
    let ana_pgp = ana.generate_pgp_key("Ana", "ana@example.com").await.unwrap();
    let ana_smime = ana.generate_smime_cert("Ana", "ana@example.com").await.unwrap();
    let luis_pgp = luis.generate_pgp_key("Luis", "luis@example.com").await.unwrap();
    let luis_smime = luis.generate_smime_cert("Luis", "luis@example.com").await.unwrap();
    assert!(ana_pgp.has_secret && ana_smime.has_secret);
    assert_eq!(ana_pgp.emails, ["ana@example.com"]);
    assert!(ana_smime.expires_at.is_some());

    // They exchange the public parts (Ana only gives the OpenPGP one).
    ana.import_crypto_key(luis_pgp.public.as_bytes(), "").await.unwrap();
    ana.import_crypto_key(luis_smime.public.as_bytes(), "").await.unwrap();
    let k = luis.import_crypto_key(ana_pgp.public.as_bytes(), "").await.unwrap();
    assert!(!k.has_secret);

    let from = addr("ana@example.com");
    let account = ana.store().account(ana_acc).unwrap();
    let mut out = OutgoingMessage {
        to: vec![addr("luis@example.com")],
        subject: "Cena".into(),
        body_text: "El viernes a las nueve.\n".into(),
        security: SecurityRequest { sign: true, encrypt: true, method: CryptoMethod::Pgp },
        ..Default::default()
    };
    // Not possible without a key chosen in the account.
    assert!(ana.build_secure(&account, &from, &out).await.is_err());
    ana.store()
        .set_account_crypto(&AccountCrypto {
            account_id: ana_acc,
            pgp_key_id: Some(ana_pgp.id),
            smime_key_id: Some(ana_smime.id),
            ..Default::default()
        })
        .unwrap();

    // OpenPGP: signed and encrypted.
    let raw = ana.build_secure(&account, &from, &out).await.unwrap().formatted();
    assert!(!String::from_utf8_lossy(&raw).contains("viernes"));
    let id = deliver(&luis, luis_acc, &raw);
    let opened = luis.open_protected(id).await.unwrap().unwrap();
    assert!(opened.protection.encrypted);
    assert!(matches!(opened.protection.signature, Some(SignatureStatus::Good { .. })));
    assert_eq!(opened.text.as_deref().map(str::trim_end), Some("El viernes a las nueve."));
    // Ana can read her own copy (in Sent).
    let id = deliver(&ana, ana_acc, &raw);
    assert!(ana.open_protected(id).await.unwrap().unwrap().text.is_some());

    // S/MIME: Luis does not have Ana's certificate yet; it is stored on receiving her signature.
    out.security.method = CryptoMethod::Smime;
    let raw = ana.build_secure(&account, &from, &out).await.unwrap().formatted();
    let id = deliver(&luis, luis_acc, &raw);
    let opened = luis.open_protected(id).await.unwrap().unwrap();
    assert_eq!(opened.protection.signature, Some(SignatureStatus::Unknown));
    assert_eq!(opened.text.as_deref().map(str::trim_end), Some("El viernes a las nueve."));
    assert_eq!(
        luis.missing_keys(CryptoMethod::Smime, &[addr("ana@example.com")]).unwrap(),
        Vec::<String>::new()
    );

    // A recipient's key is missing.
    out.to.push(addr("bea@example.com"));
    let err = ana.build_secure(&account, &from, &out).await.err().unwrap();
    assert!(err.to_string().contains("bea@example.com"), "{err}");

    // A normal message is left alone.
    let plain = deliver(&luis, luis_acc, b"From: a@b.c\r\nSubject: hola\r\n\r\nhola\r\n");
    assert!(luis.open_protected(plain).await.unwrap().is_none());

    // Without the secret key it cannot be decrypted, but the reason is given.
    luis.delete_crypto_key(luis_smime.id).await.unwrap();
    let opened = luis.open_protected(id).await.unwrap().unwrap();
    assert!(opened.protection.error.is_some());
    assert!(opened.text.is_none());
}

#[tokio::test]
async fn import_rejects_garbage_and_wrong_password() {
    let (svc, _) = person("Ana", "ana@example.com").await;
    assert!(svc.import_crypto_key(b"hola", "").await.is_err());
    assert!(svc.import_crypto_key(&[0u8, 1, 2, 3], "x").await.is_err());
    assert!(svc.generate_pgp_key("Ana", "sin-arroba").await.is_err());
    assert!(svc.store().crypto_keys().unwrap().is_empty());
}
