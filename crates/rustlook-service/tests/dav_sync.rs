// SPDX-License-Identifier: GPL-3.0-or-later
//! Sincronización CalDAV/CardDAV contra el Radicale de `scripts/test-dav-server.sh`
//! (usuario luis). Se salta sin `RUSTLOOK_TEST_DAV`.

use chrono::{TimeZone, Utc};
use rustlook_core::{NewContact, NewEvent};
use rustlook_dav::ical::{IcalEvent, parse_event, to_ics};
use rustlook_dav::vcard::{Card, parse_card, to_vcf};
use rustlook_dav::{Client, Kind};
use rustlook_secrets::{MemorySecrets, SecretKind, SecretStore};
use rustlook_service::Service;
use rustlook_store::DavCollection;
use std::sync::Arc;

#[tokio::test]
async fn sync_both_ways() {
    let Ok(base) = std::env::var("RUSTLOOK_TEST_DAV") else {
        eprintln!("RUSTLOOK_TEST_DAV no definido: prueba omitida");
        return;
    };
    let tag = format!("{}{}", std::process::id(), Utc::now().timestamp_subsec_nanos());
    // "Otro dispositivo" que escribe en el servidor directamente.
    let other = Client::new(&base, "luis", "secreto").unwrap();
    let cal_url = format!("{base}/luis/cal{tag}/");
    let book_url = format!("{base}/luis/book{tag}/");
    other.create_collection(&cal_url, Kind::Calendar, "Trabajo").await.unwrap();
    other.create_collection(&book_url, Kind::AddressBook, "Amigos").await.unwrap();
    let ev = IcalEvent {
        uid: format!("e{tag}"),
        summary: "Reunión".into(),
        description: String::new(),
        location: String::new(),
        start: Utc.with_ymd_and_hms(2026, 12, 18, 9, 0, 0).unwrap(),
        end: Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap(),
        all_day: false,
        rrule: None,
    };
    let ev_url = format!("{cal_url}e{tag}.ics");
    other.put(&ev_url, Kind::Calendar, to_ics(&ev), None).await.unwrap();
    let pepe = Card {
        uid: format!("c{tag}"),
        full_name: "Pepe".into(),
        emails: vec!["pepe@example.org".into()],
        ..Default::default()
    };
    let pepe_url = format!("{book_url}c{tag}.vcf");
    other.put(&pepe_url, Kind::AddressBook, to_vcf(&pepe), None).await.unwrap();

    let secrets = Arc::new(MemorySecrets::default());
    let svc = Service::in_memory(secrets.clone()).unwrap();

    // Contraseña mala: no se da de alta nada.
    assert!(svc.add_dav_account("Casa", &base, "luis", "mala").await.is_err());
    assert!(svc.dav_accounts().unwrap().is_empty());

    let (acc, report) = svc.add_dav_account("Casa", &base, "luis", "secreto").await.unwrap();
    assert!(acc.last_sync.is_some());
    assert!(report.downloaded >= 2, "{report:?}");
    assert!(
        secrets.get(&SecretKind::DavPassword { dav_account_id: acc.id }).await.unwrap().is_some()
    );
    let cal = svc
        .store()
        .dav_collections(DavCollection::Calendar, acc.id)
        .unwrap()
        .into_iter()
        .find(|(_, u)| *u == cal_url)
        .expect("calendario remoto creado aquí")
        .0;
    let book = svc
        .store()
        .dav_collections(DavCollection::AddressBook, acc.id)
        .unwrap()
        .into_iter()
        .find(|(_, u)| *u == book_url)
        .expect("libreta remota creada aquí")
        .0;
    assert_eq!(svc.store().calendar(cal).unwrap().calendar.name, "Trabajo");
    let items = svc.store().sync_items(DavCollection::Calendar, cal).unwrap();
    assert_eq!(items.len(), 1);
    let ev_id = items[0].id;
    assert_eq!(svc.store().event(ev_id).unwrap().event.summary, "Reunión");
    let pepe_id = svc.store().sync_items(DavCollection::AddressBook, book).unwrap()[0].id;

    // Sin cambios: no se mueve nada.
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.uploaded, r.deleted), (0, 0, 0));

    // Cambios aquí: editar el evento y crear un contacto.
    let mut e: NewEvent = svc.store().event(ev_id).unwrap().event;
    e.summary = "Reunión movida".into();
    svc.store().update_event(ev_id, &e).unwrap();
    let ana = svc
        .store()
        .add_contact(&NewContact {
            address_book_id: book,
            uid: String::new(),
            full_name: "Ana".into(),
            emails: vec!["ana@example.org".into()],
            phones: vec![],
            organization: String::new(),
            notes: String::new(),
        })
        .unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!(r.uploaded, 2, "{r:?}");
    let got =
        other.multiget(&cal_url, Kind::Calendar, std::slice::from_ref(&ev_url)).await.unwrap();
    assert_eq!(parse_event(got[0].data.as_deref().unwrap()).unwrap().summary, "Reunión movida");
    let cards = other.list(&book_url).await.unwrap();
    assert_eq!(cards.len(), 2);
    // Lo subido no vuelve a bajar ni se borra (aunque el UID lleve «@»).
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.uploaded, r.deleted), (0, 0, 0), "{r:?}");
    assert_eq!(svc.store().contact(ana.id).unwrap().contact.full_name, "Ana");

    // Cambios allí: borrar el evento y cambiar a Pepe.
    other.delete(&ev_url, None).await.unwrap();
    let etag = cards.iter().find(|c| c.url == pepe_url).unwrap().etag.clone();
    let pepe2 = Card { full_name: "Pepe García".into(), ..pepe.clone() };
    other.put(&pepe_url, Kind::AddressBook, to_vcf(&pepe2), Some(&etag)).await.unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.deleted), (1, 1), "{r:?}");
    assert!(svc.store().event(ev_id).is_err());
    assert_eq!(svc.store().contact(pepe_id).unwrap().contact.full_name, "Pepe García");

    // Conflicto: los dos cambian a Pepe; gana el servidor.
    let etag =
        other.list(&book_url).await.unwrap().into_iter().find(|c| c.url == pepe_url).unwrap().etag;
    let pepe3 = Card { full_name: "Pepe (servidor)".into(), ..pepe.clone() };
    other.put(&pepe_url, Kind::AddressBook, to_vcf(&pepe3), Some(&etag)).await.unwrap();
    let mut c = svc.store().contact(pepe_id).unwrap().contact;
    c.full_name = "Pepe (aquí)".into();
    svc.store().update_contact(pepe_id, &c).unwrap();
    svc.sync_dav(acc.id).await.unwrap();
    assert_eq!(svc.store().contact(pepe_id).unwrap().contact.full_name, "Pepe (servidor)");
    let got = other
        .multiget(&book_url, Kind::AddressBook, std::slice::from_ref(&pepe_url))
        .await
        .unwrap();
    assert_eq!(parse_card(got[0].data.as_deref().unwrap()).unwrap().full_name, "Pepe (servidor)");

    // Borrar aquí: se borra allí.
    svc.store().delete_contact(ana.id).unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!(r.deleted, 1, "{r:?}");
    assert_eq!(other.list(&book_url).await.unwrap().len(), 1);

    // Calendario borrado en el servidor: desaparece aquí.
    other.delete(&cal_url, None).await.unwrap();
    svc.sync_dav(acc.id).await.unwrap();
    assert!(svc.store().calendar(cal).is_err());

    // Quitar la cuenta: se van sus datos y la contraseña.
    svc.remove_dav_account(acc.id).await.unwrap();
    assert!(svc.store().contact(pepe_id).is_err());
    assert!(
        secrets.get(&SecretKind::DavPassword { dav_account_id: acc.id }).await.unwrap().is_none()
    );
    other.delete(&book_url, None).await.unwrap();
}
