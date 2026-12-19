// SPDX-License-Identifier: GPL-3.0-or-later
//! Filtro de spam contra un IMAP real. Se salta si no se define `RUSTLOOK_TEST_IMAP`.

use rustlook_core::config::Config;
use rustlook_core::{FolderRole, NewAccount, Security, ServerConfig};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

#[tokio::test]
async fn learns_from_moves_and_filters_new_mail() {
    let Some(addr) = std::env::var("RUSTLOOK_TEST_IMAP").ok() else { return };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let srv = ServerConfig {
        host: host.into(),
        port: port.parse().unwrap(),
        security: Security::Tls,
        username: "luis@example.com".into(),
    };
    let svc = Service::in_memory(Arc::new(MemorySecrets::default()))
        .unwrap()
        .with_insecure_tls_for_tests();
    let mut cfg = Config::default();
    cfg.spam.min_trained = 2;
    svc.set_settings(&cfg);
    let acc = svc
        .add_account(
            &NewAccount {
                auth: Default::default(),
                display_name: "Luis".into(),
                email: "luis@example.com".into(),
                imap: srv.clone(),
                smtp: srv,
            },
            "secreto",
        )
        .await
        .unwrap();
    svc.sync_account(acc.id).await.unwrap();
    let folder = |role| {
        svc.store().folders(acc.id).unwrap().into_iter().find(|f| f.role == Some(role)).unwrap()
    };
    let tag = format!("S{}", std::process::id());
    let append = |from: &str, subject: String, body: &str, extra: &str| {
        format!(
            "From: {from}\r\nTo: luis@example.com\r\nSubject: {subject}\r\n{extra}\r\n{body}\r\n"
        )
    };
    let account = svc.store().account(acc.id).unwrap();
    let mut client = svc.imap_connect(&account).await.unwrap();
    let spammy =
        "Gana dinero gratis desde casa, oferta exclusiva, haz clic http://dinero-facil.biz";
    let hammy = "Hola Luis, revisamos el presupuesto del proyecto en la reunión del lunes";
    for i in 0..2 {
        client
            .append(
                "INBOX",
                None,
                append("promo@ofertas.biz", format!("Oferta {tag} {i}"), spammy, "").as_bytes(),
            )
            .await
            .unwrap();
        client
            .append(
                "INBOX",
                None,
                append("marta@empresa.es", format!("Proyecto {tag} {i}"), hammy, "").as_bytes(),
            )
            .await
            .unwrap();
    }
    let _ = client.logout().await;
    svc.sync_account(acc.id).await.unwrap();

    // Enseñar: las ofertas a Correo no deseado (moviéndolas) y el resto como bueno.
    let inbox = folder(FolderRole::Inbox);
    let junk = folder(FolderRole::Junk);
    // Sin guardar el bloqueo de la BD durante el bucle (move_message lo necesita).
    let listed = svc.store().messages(inbox.id, 500, 0).unwrap();
    for m in listed {
        if m.subject.starts_with(&format!("Oferta {tag}")) {
            svc.move_message(m.id, junk.id).await.unwrap();
        } else if m.subject.starts_with(&format!("Proyecto {tag}")) {
            svc.train_spam(m.id, false).unwrap();
        }
    }
    let t = svc.spam_stats().unwrap();
    assert!(t.spam >= 2 && t.ham >= 2, "{t:?}");

    // Llega correo nuevo: la oferta se aparta, lo del proyecto se queda, y lo que
    // el servidor marca como spam también se aparta.
    let mut client = svc.imap_connect(&account).await.unwrap();
    for raw in [
        append("otra@ofertas.biz", format!("Nueva oferta {tag}"), spammy, ""),
        append("marta@empresa.es", format!("Más proyecto {tag}"), hammy, ""),
        append("x@ejemplo.org", format!("Marcado {tag}"), "hola", "X-Spam-Flag: YES\r\n"),
    ] {
        client.append("INBOX", None, raw.as_bytes()).await.unwrap();
    }
    let _ = client.logout().await;
    let r = svc.sync_account(acc.id).await.unwrap();
    assert_eq!(r.spam, 2, "{r:?}");
    svc.sync_account(acc.id).await.unwrap();
    let subjects = |f: i64| -> Vec<String> {
        svc.store().messages(f, 500, 0).unwrap().into_iter().map(|m| m.subject).collect()
    };
    let (inb, jnk) = (subjects(inbox.id), subjects(junk.id));
    assert!(inb.contains(&format!("Más proyecto {tag}")));
    assert!(jnk.contains(&format!("Nueva oferta {tag}")), "{jnk:?}");
    assert!(jnk.contains(&format!("Marcado {tag}")));

    // «No es spam» lo devuelve a la bandeja de entrada.
    let wrong = svc
        .store()
        .messages(junk.id, 500, 0)
        .unwrap()
        .into_iter()
        .find(|m| m.subject == format!("Marcado {tag}"))
        .unwrap();
    svc.mark_spam(wrong.id, false).await.unwrap();
    svc.sync_account(acc.id).await.unwrap();
    assert!(subjects(inbox.id).contains(&format!("Marcado {tag}")));
}
