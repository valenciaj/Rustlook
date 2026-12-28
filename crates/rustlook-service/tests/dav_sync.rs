// SPDX-License-Identifier: GPL-3.0-or-later
//! CalDAV/CardDAV sync against the Radicale from `scripts/test-dav-server.sh` (user luis).
//! Skipped without `RUSTLOOK_TEST_DAV`.

use chrono::{TimeZone, Utc};
use rustlook_core::{CustomField, NewContact, NewEvent};
use rustlook_dav::ical::{IcalEvent, parse_event, to_ics};
use rustlook_dav::vcard::{Card, Photo, parse_card, to_vcf};
use rustlook_dav::{Client, Kind};
use rustlook_secrets::{MemorySecrets, SecretKind, SecretStore};
use rustlook_service::Service;
use rustlook_store::DavCollection;
use std::sync::Arc;

const GIF: &[u8] = b"GIF89a\x01\0\x01\0\0\0\0;";

#[tokio::test]
async fn sync_both_ways() {
    let Ok(base) = std::env::var("RUSTLOOK_TEST_DAV") else {
        eprintln!("RUSTLOOK_TEST_DAV not set: test skipped");
        return;
    };
    let tag = format!("{}{}", std::process::id(), Utc::now().timestamp_subsec_nanos());
    // "Another device" writing directly to the server.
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
        reminder: Default::default(),
    };
    let ev_url = format!("{cal_url}e{tag}.ics");
    other.put(&ev_url, Kind::Calendar, to_ics(&ev), None).await.unwrap();
    let pepe = Card {
        uid: format!("c{tag}"),
        full_name: "Pepe".into(),
        emails: vec!["pepe@example.org".into()],
        photo: Some(Photo::Data(GIF.to_vec())),
        ..Default::default()
    };
    let pepe_url = format!("{book_url}c{tag}.vcf");
    other.put(&pepe_url, Kind::AddressBook, to_vcf(&pepe), None).await.unwrap();

    let secrets = Arc::new(MemorySecrets::default());
    let svc = Service::in_memory(secrets.clone()).unwrap();

    // Bad password: nothing is added.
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
        .expect("remote calendar created here")
        .0;
    let book = svc
        .store()
        .dav_collections(DavCollection::AddressBook, acc.id)
        .unwrap()
        .into_iter()
        .find(|(_, u)| *u == book_url)
        .expect("remote address book created here")
        .0;
    assert_eq!(svc.store().calendar(cal).unwrap().calendar.name, "Trabajo");
    let items = svc.store().sync_items(DavCollection::Calendar, cal).unwrap();
    assert_eq!(items.len(), 1);
    let ev_id = items[0].id;
    assert_eq!(svc.store().event(ev_id).unwrap().event.summary, "Reunión");
    let pepe_id = svc.store().sync_items(DavCollection::AddressBook, book).unwrap()[0].id;

    assert_eq!(svc.store().contact_photo(pepe_id).unwrap().as_deref(), Some(GIF));

    // No changes: nothing moves.
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.uploaded, r.deleted), (0, 0, 0));

    // Changes here: edit the event and create a contact.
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
            ..Default::default()
        })
        .unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!(r.uploaded, 2, "{r:?}");
    let got =
        other.multiget(&cal_url, Kind::Calendar, std::slice::from_ref(&ev_url)).await.unwrap();
    assert_eq!(parse_event(got[0].data.as_deref().unwrap()).unwrap().summary, "Reunión movida");
    let cards = other.list(&book_url).await.unwrap();
    assert_eq!(cards.len(), 2);
    // What was uploaded is not downloaded again or deleted (even if the UID has "@").
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.uploaded, r.deleted), (0, 0, 0), "{r:?}");
    assert_eq!(svc.store().contact(ana.id).unwrap().contact.full_name, "Ana");

    // What another program added to the event stays when it is changed here.
    let etag = got[0].etag.clone();
    let guest = "ATTENDEE;CN=Luis;PARTSTAT=ACCEPTED:mailto:luis@example.org";
    let rich = got[0].data.as_deref().unwrap();
    let rich = rich.replace("END:VEVENT", &format!("{guest}\r\nEND:VEVENT"));
    other.put(&ev_url, Kind::Calendar, rich, Some(&etag)).await.unwrap();
    svc.sync_dav(acc.id).await.unwrap();
    e.location = "Sala 2".into();
    svc.store().update_event(ev_id, &e).unwrap();
    svc.sync_dav(acc.id).await.unwrap();
    let got =
        other.multiget(&cal_url, Kind::Calendar, std::slice::from_ref(&ev_url)).await.unwrap();
    let ics = got[0].data.as_deref().unwrap().replace("\r\n ", "");
    assert!(ics.contains(guest) && ics.contains("LOCATION:Sala 2"), "{ics}");

    // Changes there: delete the event and change Pepe.
    other.delete(&ev_url, None).await.unwrap();
    let etag = cards.iter().find(|c| c.url == pepe_url).unwrap().etag.clone();
    let pepe2 = Card { full_name: "Pepe García".into(), ..pepe.clone() };
    other.put(&pepe_url, Kind::AddressBook, to_vcf(&pepe2), Some(&etag)).await.unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.deleted), (1, 1), "{r:?}");
    assert!(svc.store().event(ev_id).is_err());
    assert_eq!(svc.store().contact(pepe_id).unwrap().contact.full_name, "Pepe García");

    // Both change Pepe's name: the last change, made here, is used and the other one waits.
    let etag =
        other.list(&book_url).await.unwrap().into_iter().find(|c| c.url == pepe_url).unwrap().etag;
    let pepe3 =
        Card { full_name: "Pepe (servidor)".into(), organization: "ACME".into(), ..pepe.clone() };
    other.put(&pepe_url, Kind::AddressBook, to_vcf(&pepe3), Some(&etag)).await.unwrap();
    let mut c = svc.store().contact(pepe_id).unwrap().contact;
    c.full_name = "Pepe (aquí)".into();
    svc.store().update_contact(pepe_id, &c).unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.merged, r.conflicts, r.uploaded), (1, 1, 1), "{r:?}");
    let c = svc.store().contact(pepe_id).unwrap().contact;
    assert_eq!((c.full_name.as_str(), c.organization.as_str()), ("Pepe (aquí)", "ACME"));
    let clash = svc.store().sync_conflicts().unwrap().remove(0);
    assert_eq!((clash.item_id, clash.kept_local, clash.fields.len()), (pepe_id, true, 1));
    assert_eq!(clash.fields[0].other, "Pepe (servidor)");
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.uploaded, r.deleted), (0, 0, 0), "{r:?}");
    // On second thoughts, the server's.
    svc.store().resolve_conflict(clash.id, true).unwrap();
    assert!(svc.store().sync_conflicts().unwrap().is_empty());
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.uploaded, r.merged), (1, 0), "{r:?}");
    let got = other
        .multiget(&book_url, Kind::AddressBook, std::slice::from_ref(&pepe_url))
        .await
        .unwrap();
    assert_eq!(parse_card(got[0].data.as_deref().unwrap()).unwrap().full_name, "Pepe (servidor)");

    // What Rustlook does not show stays on the server, and categories and custom fields go up.
    let etag =
        other.list(&book_url).await.unwrap().into_iter().find(|c| c.url == pepe_url).unwrap().etag;
    let rich =
        to_vcf(&pepe3).replace("END:VCARD", "BDAY:19800503\r\nCATEGORIES:Amigos\r\nEND:VCARD");
    other.put(&pepe_url, Kind::AddressBook, rich, Some(&etag)).await.unwrap();
    svc.sync_dav(acc.id).await.unwrap();
    let mut c = svc.store().contact(pepe_id).unwrap().contact;
    assert_eq!(c.categories, ["Amigos"]);
    c.categories.push("Trabajo".into());
    c.custom = vec![CustomField { label: "Talla".into(), value: "M".into() }];
    svc.store().update_contact(pepe_id, &c).unwrap();
    svc.sync_dav(acc.id).await.unwrap();
    let got = other
        .multiget(&book_url, Kind::AddressBook, std::slice::from_ref(&pepe_url))
        .await
        .unwrap();
    let vcf = got[0].data.as_deref().unwrap();
    assert!(vcf.contains("BDAY:19800503"), "{vcf}");
    let card = parse_card(vcf).unwrap();
    assert_eq!(card.categories.as_deref(), Some(c.categories.as_slice()));
    assert_eq!(card.custom.as_deref(), Some(c.custom.as_slice()));

    // Delete here: deleted there.
    svc.store().delete_contact(ana.id).unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!(r.deleted, 1, "{r:?}");
    assert_eq!(other.list(&book_url).await.unwrap().len(), 1);

    // Calendar deleted on the server: disappears here.
    other.delete(&cal_url, None).await.unwrap();
    svc.sync_dav(acc.id).await.unwrap();
    assert!(svc.store().calendar(cal).is_err());

    // Removing the account: its data and password go away.
    svc.remove_dav_account(acc.id).await.unwrap();
    assert!(svc.store().contact(pepe_id).is_err());
    assert!(
        secrets.get(&SecretKind::DavPassword { dav_account_id: acc.id }).await.unwrap().is_none()
    );
    other.delete(&book_url, None).await.unwrap();
}

/// Changes on both sides that do not clash, and deletions against changes.
// Each test that counts changes has its own user: they run at the same time.
#[tokio::test]
async fn combines_changes_of_both_sides() {
    let Ok(base) = std::env::var("RUSTLOOK_TEST_DAV") else {
        eprintln!("RUSTLOOK_TEST_DAV not set: test skipped");
        return;
    };
    let tag = format!("m{}{}", std::process::id(), Utc::now().timestamp_subsec_nanos());
    let other = Client::new(&base, "marta", "secreto").unwrap();
    let cal_url = format!("{base}/marta/{tag}/");
    other.create_collection(&cal_url, Kind::Calendar, &tag).await.unwrap();
    let ev = |n: usize| IcalEvent {
        uid: format!("{tag}-{n}"),
        summary: format!("Cita {n}"),
        description: String::new(),
        location: "Sala 1".into(),
        start: Utc.with_ymd_and_hms(2026, 12, 18, 9, 0, 0).unwrap(),
        end: Utc.with_ymd_and_hms(2026, 12, 18, 10, 0, 0).unwrap(),
        all_day: false,
        rrule: None,
        reminder: Default::default(),
    };
    let url = |n: usize| format!("{cal_url}{tag}-{n}.ics");
    for n in 0..5 {
        other.put(&url(n), Kind::Calendar, to_ics(&ev(n)), None).await.unwrap();
    }
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let (acc, _) = svc.add_dav_account("Ana", &base, "marta", "secreto").await.unwrap();
    let cal = svc
        .store()
        .dav_collections(DavCollection::Calendar, acc.id)
        .unwrap()
        .into_iter()
        .find(|(_, u)| *u == cal_url)
        .unwrap()
        .0;
    let ids: Vec<i64> = svc
        .store()
        .events_between(ev(0).start, ev(0).end, Some(cal))
        .unwrap()
        .into_iter()
        .map(|e| (e.event.uid, e.id))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_values()
        .collect();
    let edit = |n: usize, f: &dyn Fn(&mut NewEvent)| {
        let mut e = svc.store().event(ids[n]).unwrap().event;
        f(&mut e);
        svc.store().update_event(ids[n], &e).unwrap();
    };
    let put = async |n: usize, e: IcalEvent| {
        let etag = other.list(&cal_url).await.unwrap().into_iter().find(|r| r.url == url(n));
        let etag = etag.unwrap().etag;
        other.put(&url(n), Kind::Calendar, to_ics(&e), Some(&etag)).await.unwrap();
    };

    // 0: different fields. 1: changed here, deleted there. 2: deleted here, changed there.
    // 3: deleted here, and there it was only saved again. 4: the same change on both sides.
    edit(0, &|e| e.location = "Sala 2".into());
    put(0, IcalEvent { summary: "Cita movida".into(), ..ev(0) }).await;
    edit(1, &|e| e.description = "Importante".into());
    other.delete(&url(1), None).await.unwrap();
    svc.store().delete_event(ids[2]).unwrap();
    put(2, IcalEvent { location: "Sala 9".into(), ..ev(2) }).await;
    svc.store().delete_event(ids[3]).unwrap();
    // Radicale's ETag depends on the content.
    let again = to_ics(&ev(3)).replace("END:VEVENT", "CATEGORIES:x\r\nEND:VEVENT");
    let etag = other.list(&cal_url).await.unwrap().into_iter().find(|r| r.url == url(3)).unwrap();
    other.put(&url(3), Kind::Calendar, again, Some(&etag.etag)).await.unwrap();
    edit(4, &|e| e.location = "Sala 5".into());
    put(4, IcalEvent { location: "Sala 5".into(), ..ev(4) }).await;

    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.merged, r.conflicts, r.deleted), (2, 0, 1), "{r:?}");
    assert!(svc.store().sync_conflicts().unwrap().is_empty());
    let e = svc.store().event(ids[0]).unwrap().event;
    assert_eq!((e.summary.as_str(), e.location.as_str()), ("Cita movida", "Sala 2"));
    let mut there: Vec<_> = other
        .multiget(&cal_url, Kind::Calendar, &(0..5).map(url).collect::<Vec<_>>())
        .await
        .unwrap()
        .iter()
        .filter_map(|r| parse_event(r.data.as_deref()?))
        .map(|e| (e.summary, e.location, e.description))
        .collect();
    there.sort();
    let t = |s: &str, l: &str, d: &str| (s.to_string(), l.to_string(), d.to_string());
    assert_eq!(
        there,
        [
            t("Cita 1", "Sala 1", "Importante"),
            t("Cita 2", "Sala 9", ""),
            t("Cita 4", "Sala 5", ""),
            t("Cita movida", "Sala 2", ""),
        ]
    );
    assert_eq!(svc.store().events_between(ev(0).start, ev(0).end, Some(cal)).unwrap().len(), 4);
    // Settled: nothing else moves.
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.uploaded, r.deleted), (0, 0, 0), "{r:?}");
    other.delete(&cal_url, None).await.unwrap();
}

/// Test "Google": accepts `Bearer tok-g`, turns `/{email}/…` into `/ana/` and forwards to
/// Radicale with username and password.
async fn fake_google(radicale: String) -> String {
    use axum::{body::Bytes, extract::Request, http::StatusCode, response::IntoResponse};
    let http = reqwest::Client::new();
    let app = axum::Router::new().fallback(move |req: Request| {
        let (http, radicale) = (http.clone(), radicale.clone());
        async move {
            let auth = req.headers().get("authorization").and_then(|v| v.to_str().ok());
            if auth != Some("Bearer tok-g") {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let path = req
                .uri()
                .path_and_query()
                .map(|p| p.as_str().to_string())
                .unwrap_or_default()
                .replace("/carlos@gmail.com/user", "/ana/")
                .replace("/carlos@gmail.com/", "/ana/");
            let (parts, body) = req.into_parts();
            let body = axum::body::to_bytes(body, usize::MAX).await.unwrap_or_default();
            let mut fwd = http
                .request(parts.method.clone(), format!("{radicale}{path}"))
                .basic_auth("ana", Some("secreto"))
                .body(body.to_vec());
            for h in ["depth", "content-type", "if-match", "if-none-match"] {
                if let Some(v) = parts.headers.get(h) {
                    fwd = fwd.header(h, v);
                }
            }
            let r = fwd.send().await.unwrap();
            let status = StatusCode::from_u16(r.status().as_u16()).unwrap();
            let etag = r.headers().get("etag").cloned();
            let bytes: Bytes = r.bytes().await.unwrap_or_default();
            let mut resp = (status, bytes).into_response();
            if let Some(e) = etag {
                resp.headers_mut().insert("etag", e);
            }
            resp
        }
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}/")
}

#[tokio::test]
async fn google_account_uses_its_token() {
    // User ana: that way it does not clash with `sync_both_ways` (luis), which runs at the same
    // time.
    use chrono::Duration;
    use rustlook_core::{AuthMethod, NewAccount, OAuthProvider, Security, ServerConfig};
    use rustlook_oauth::Tokens;
    use rustlook_service::{Error, cloud::CloudEndpoints};
    let Ok(base) = std::env::var("RUSTLOOK_TEST_DAV") else {
        eprintln!("RUSTLOOK_TEST_DAV not set: test skipped");
        return;
    };
    let tag = format!("g{}{}", std::process::id(), Utc::now().timestamp_subsec_nanos());
    let other = Client::new(&base, "ana", "secreto").unwrap();
    let cal_url = format!("{base}/ana/{tag}/");
    other.create_collection(&cal_url, Kind::Calendar, "Google de pruebas").await.unwrap();

    let google = fake_google(base.clone()).await;
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    svc.set_cloud_endpoints(CloudEndpoints {
        google_caldav: google.clone(),
        google_carddav: google.clone(),
        ..Default::default()
    });
    let server = |h: &str| ServerConfig {
        host: h.into(),
        port: 993,
        security: Security::Tls,
        username: "carlos@gmail.com".into(),
    };
    let new = NewAccount {
        display_name: "Carlos".into(),
        email: "carlos@gmail.com".into(),
        imap: server("imap.gmail.com"),
        smtp: server("smtp.gmail.com"),
        auth: AuthMethod::OAuth { provider: OAuthProvider::Google },
        jmap: None,
    };
    let tokens = |t: &str| Tokens {
        access_token: t.into(),
        refresh_token: Some("r".into()),
        expires_at: Utc::now() + Duration::hours(1),
    };

    // Token without calendar permission: authorise again, and nothing is left halfway.
    let g = svc.add_oauth_account(&new, &tokens("sin-permiso")).await.unwrap();
    let err = svc.link_cloud(g.id).await.unwrap_err();
    assert!(matches!(err, Error::ReauthRequired(id) if id == g.id), "{err}");
    assert!(svc.dav_accounts().unwrap().is_empty());

    svc.save_tokens(&g, &tokens("tok-g")).await.unwrap();
    let (dav, _) = svc.link_cloud(g.id).await.unwrap();
    assert_eq!((dav.mail_account_id, dav.name.as_str()), (Some(g.id), "Google · carlos@gmail.com"));
    let cal = svc
        .store()
        .calendars()
        .unwrap()
        .into_iter()
        .find(|c| c.calendar.name == "Google de pruebas")
        .expect("Google calendar discovered");
    assert_eq!(cal.dav_account_id, Some(dav.id));
    // Not twice.
    assert!(svc.link_cloud(g.id).await.is_err());

    // An event created here is uploaded with the token.
    let start = Utc.with_ymd_and_hms(2026, 12, 20, 9, 0, 0).unwrap();
    svc.store()
        .add_event(&NewEvent {
            calendar_id: cal.id,
            uid: String::new(),
            summary: "Desde Rustlook".into(),
            description: String::new(),
            location: String::new(),
            start,
            end: start + Duration::hours(1),
            all_day: false,
            rrule: None,
            reminder: Default::default(),
        })
        .unwrap();
    assert_eq!(svc.sync_dav(dav.id).await.unwrap().uploaded, 1);
    assert_eq!(other.list(&cal_url).await.unwrap().len(), 1);

    // Deleting the mail account takes its linked calendar with it.
    svc.remove_account(g.id).await.unwrap();
    assert!(svc.dav_accounts().unwrap().is_empty());
    other.delete(&cal_url, None).await.unwrap();
}

/// Changes here are uploaded on their own, and those of another device are found with the
/// sync-token.
#[tokio::test]
async fn instant_and_incremental() {
    let Ok(base) = std::env::var("RUSTLOOK_TEST_DAV") else {
        eprintln!("RUSTLOOK_TEST_DAV not set: test skipped");
        return;
    };
    let tag = format!("{}{}", std::process::id(), Utc::now().timestamp_subsec_nanos());
    let other = Client::new(&base, "nora", "secreto").unwrap();
    let book_url = format!("{base}/nora/live{tag}/");
    other.create_collection(&book_url, Kind::AddressBook, "Al momento").await.unwrap();
    let card = |name: &str| Card {
        uid: format!("{name}{tag}"),
        full_name: name.into(),
        emails: vec!["x@example.org".into()],
        ..Default::default()
    };
    for name in ["uno", "dos"] {
        let url = format!("{book_url}{name}.vcf");
        other.put(&url, Kind::AddressBook, to_vcf(&card(name)), None).await.unwrap();
    }

    let svc = Arc::new(Service::in_memory(Arc::new(MemorySecrets::default())).unwrap());
    let (acc, _) = svc.add_dav_account("Ana", &base, "nora", "secreto").await.unwrap();
    let find = |svc: &Service| {
        let all = svc.store().dav_collections(DavCollection::AddressBook, acc.id).unwrap();
        all.into_iter().find(|(_, u)| *u == book_url).unwrap().0
    };
    let book = find(&svc);
    let state = svc.store().collection_state(DavCollection::AddressBook, book).unwrap();
    assert!(state.version.is_some() && state.token.is_some(), "{state:?}");

    // The server only says what has changed since the token.
    let one = format!("{book_url}uno.vcf");
    let two = format!("{book_url}dos.vcf");
    let etag = other.list(&book_url).await.unwrap().into_iter().find(|r| r.url == one).unwrap();
    let new = Card { full_name: "Uno bis".into(), ..card("uno") };
    other.put(&one, Kind::AddressBook, to_vcf(&new), Some(&etag.etag)).await.unwrap();
    other.delete(&two, None).await.unwrap();
    let ch = other.changes(&book_url, state.token.as_deref().unwrap()).await.unwrap();
    assert_eq!(ch.changed.iter().map(|r| &r.url).collect::<Vec<_>>(), [&one]);
    assert_eq!(ch.removed, [two]);
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.deleted), (1, 1), "{r:?}");
    let names = |svc: &Service| -> Vec<String> {
        let store = svc.store();
        let items = store.sync_items(DavCollection::AddressBook, book).unwrap();
        items.iter().map(|i| store.contact(i.id).unwrap().contact.full_name).collect()
    };
    assert_eq!(names(&svc), ["Uno bis"]);

    // A token that the server does not know: the whole list is compared.
    let odd = rustlook_store::CollectionState {
        version: Some("otra".into()),
        token: Some("http://radicale.org/ns/sync/inventado".into()),
    };
    svc.store().set_collection_state(DavCollection::AddressBook, book, &odd).unwrap();
    let three = format!("{book_url}tres.vcf");
    other.put(&three, Kind::AddressBook, to_vcf(&card("tres")), None).await.unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.deleted), (1, 0), "{r:?}");
    assert_ne!(svc.store().collection_state(DavCollection::AddressBook, book).unwrap(), odd);

    // Without asking for a sync, a new contact reaches the server.
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let watcher = {
        let svc = svc.clone();
        tokio::spawn(async move { svc.watch_dav(tx).await })
    };
    let contact = NewContact {
        address_book_id: book,
        full_name: "Al momento".into(),
        emails: vec!["ya@example.org".into()],
        ..Default::default()
    };
    svc.store().add_contact(&contact).unwrap();
    let wait = std::time::Duration::from_secs(15);
    let done = tokio::time::timeout(wait, rx.recv()).await.expect("not uploaded").unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].1.as_ref().unwrap().uploaded, 1);
    assert_eq!(other.list(&book_url).await.unwrap().len(), 3);
    assert!(svc.store().dav_accounts_to_upload().unwrap().is_empty());
    drop(rx);
    tokio::time::timeout(wait, watcher).await.expect("watch_dav did not end").unwrap();
}
