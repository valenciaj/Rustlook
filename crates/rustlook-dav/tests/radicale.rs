// SPDX-License-Identifier: GPL-3.0-or-later
//! Contra el Radicale de `scripts/test-dav-server.sh`. Se salta sin `RUSTLOOK_TEST_DAV`.

use chrono::{TimeZone, Utc};
use rustlook_dav::ical::{IcalEvent, parse_event, to_ics};
use rustlook_dav::vcard::{Card, parse_card, to_vcf};
use rustlook_dav::{Client, Error, Kind};

fn server() -> Option<String> {
    std::env::var("RUSTLOOK_TEST_DAV").ok()
}

#[tokio::test]
async fn discover_put_get_delete() {
    let Some(base) = server() else {
        eprintln!("RUSTLOOK_TEST_DAV no definido: prueba omitida");
        return;
    };
    let tag = format!("{}{}", std::process::id(), Utc::now().timestamp_subsec_nanos());
    let c = Client::new(&base, "ana", "secreto").unwrap();
    assert!(matches!(
        Client::new(&base, "ana", "mala").unwrap().discover().await,
        Err(Error::Auth)
    ));

    let cal_url = format!("{base}/ana/cal{tag}/");
    let book_url = format!("{base}/ana/book{tag}/");
    c.create_collection(&cal_url, Kind::Calendar, "Trabajo & casa").await.unwrap();
    c.create_collection(&book_url, Kind::AddressBook, "Amigos").await.unwrap();
    let cols = c.discover().await.unwrap();
    let cal = cols.iter().find(|x| x.url == cal_url).expect("calendario descubierto");
    assert_eq!((cal.kind, cal.name.as_str()), (Kind::Calendar, "Trabajo & casa"));
    assert!(cols.iter().any(|x| x.url == book_url && x.kind == Kind::AddressBook));

    let ev = IcalEvent {
        uid: format!("{tag}@rustlook"),
        summary: "Reunión".into(),
        description: String::new(),
        location: "Sala 2".into(),
        start: Utc.with_ymd_and_hms(2026, 12, 18, 9, 0, 0).unwrap(),
        end: Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap(),
        all_day: false,
        rrule: Some("FREQ=WEEKLY".into()),
    };
    let ev_url = format!("{cal_url}{tag}.ics");
    c.put(&ev_url, Kind::Calendar, to_ics(&ev), None).await.unwrap();
    // Crear otra vez el mismo: ya existe.
    assert!(matches!(
        c.put(&ev_url, Kind::Calendar, to_ics(&ev), None).await,
        Err(Error::Conflict)
    ));

    let list = c.list(&cal_url).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].url, ev_url);
    let got = c.multiget(&cal_url, Kind::Calendar, std::slice::from_ref(&ev_url)).await.unwrap();
    assert_eq!(parse_event(got[0].data.as_deref().unwrap()).unwrap(), ev);

    // Cambiar con el ETag correcto vale; con uno viejo, conflicto.
    let old = list[0].etag.clone();
    let changed = IcalEvent { summary: "Reunión movida".into(), ..ev.clone() };
    c.put(&ev_url, Kind::Calendar, to_ics(&changed), Some(&old)).await.unwrap();
    assert!(matches!(
        c.put(&ev_url, Kind::Calendar, to_ics(&ev), Some(&old)).await,
        Err(Error::Conflict)
    ));

    let card = Card {
        uid: format!("c{tag}"),
        full_name: "Pepe Pérez".into(),
        emails: vec!["pepe@example.org".into()],
        ..Default::default()
    };
    let card_url = format!("{book_url}{tag}.vcf");
    c.put(&card_url, Kind::AddressBook, to_vcf(&card), None).await.unwrap();
    let got =
        c.multiget(&book_url, Kind::AddressBook, std::slice::from_ref(&card_url)).await.unwrap();
    assert_eq!(parse_card(got[0].data.as_deref().unwrap()).unwrap(), card);

    c.delete(&ev_url, None).await.unwrap();
    c.delete(&ev_url, None).await.unwrap(); // ya no está: no es error
    assert!(c.list(&cal_url).await.unwrap().is_empty());
}
