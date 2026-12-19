// SPDX-License-Identifier: GPL-3.0-or-later
//! Tareas (VTODO) por CalDAV contra el Radicale de `scripts/test-dav-server.sh`
//! (usuario ana). Se salta sin `RUSTLOOK_TEST_DAV`.

use chrono::{TimeZone, Utc};
use rustlook_core::{NewTask, TaskStatus};
use rustlook_dav::ical::{IcalTodo, parse_todo, todo_to_ics};
use rustlook_dav::{Client, Kind};
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use rustlook_store::DavCollection;
use std::sync::Arc;

#[tokio::test]
async fn tasks_sync_both_ways() {
    let Ok(base) = std::env::var("RUSTLOOK_TEST_DAV") else {
        eprintln!("RUSTLOOK_TEST_DAV no definido: prueba omitida");
        return;
    };
    let tag = format!("{}{}", std::process::id(), Utc::now().timestamp_subsec_nanos());
    let other = Client::new(&base, "ana", "secreto").unwrap();
    let cal_url = format!("{base}/ana/tareas{tag}/");
    other.create_collection(&cal_url, Kind::Calendar, "Pendientes").await.unwrap();
    let remote = IcalTodo {
        uid: format!("t{tag}"),
        summary: "Renovar DNI".into(),
        description: "Cita previa".into(),
        due: Some(Utc.with_ymd_and_hms(2026, 12, 30, 0, 0, 0).unwrap()),
        all_day: true,
        priority: 1,
        status: TaskStatus::NeedsAction,
        percent: 0,
        completed: None,
    };
    let todo_url = format!("{cal_url}t{tag}.ics");
    other.put(&todo_url, Kind::Calendar, todo_to_ics(&remote), None).await.unwrap();

    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let (acc, _) = svc.add_dav_account("Casa", &base, "ana", "secreto").await.unwrap();
    let cal = svc
        .store()
        .dav_collections(DavCollection::Calendar, acc.id)
        .unwrap()
        .into_iter()
        .find(|(_, u)| *u == cal_url)
        .expect("calendario remoto creado aquí")
        .0;
    let c = svc.store().calendar(cal).unwrap();
    assert!(c.events && c.tasks, "{c:?}");

    // Bajada: la tarea llega como tarea, no como evento.
    let items = svc.store().sync_items(DavCollection::Tasks, cal).unwrap();
    assert_eq!(items.len(), 1);
    assert!(svc.store().sync_items(DavCollection::Calendar, cal).unwrap().is_empty());
    let id = items[0].id;
    let t = svc.store().task(id).unwrap().task;
    assert_eq!((t.summary.as_str(), t.priority, t.all_day), ("Renovar DNI", 1, true));
    assert_eq!(t.due, remote.due);

    // Sin cambios no se mueve nada.
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!((r.downloaded, r.uploaded, r.deleted), (0, 0, 0));

    // Hecha aquí → sube con COMPLETED.
    svc.store().set_task_status(id, TaskStatus::Completed).unwrap();
    let new = svc
        .store()
        .add_task(&NewTask {
            calendar_id: cal,
            summary: "Llamar a Luis".into(),
            ..Default::default()
        })
        .unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!(r.uploaded, 2, "{r:?}");
    let got =
        other.multiget(&cal_url, Kind::Calendar, std::slice::from_ref(&todo_url)).await.unwrap();
    let up = parse_todo(got[0].data.as_deref().unwrap()).unwrap();
    assert_eq!((up.status, up.percent), (TaskStatus::Completed, 100));
    assert!(up.completed.is_some());
    assert_eq!(other.list(&cal_url).await.unwrap().len(), 2);

    // Cambio allí → baja.
    let etag =
        other.list(&cal_url).await.unwrap().into_iter().find(|r| r.url == todo_url).unwrap().etag;
    let reopened = IcalTodo { status: TaskStatus::InProcess, percent: 50, completed: None, ..up };
    other.put(&todo_url, Kind::Calendar, todo_to_ics(&reopened), Some(&etag)).await.unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!(r.downloaded, 1, "{r:?}");
    let t = svc.store().task(id).unwrap().task;
    assert_eq!((t.status, t.percent, t.completed), (TaskStatus::InProcess, 50, None));

    // Borrada aquí → se borra allí; borrada allí → se borra aquí.
    svc.store().delete_task(new.id).unwrap();
    other.delete(&todo_url, None).await.unwrap();
    let r = svc.sync_dav(acc.id).await.unwrap();
    assert_eq!(r.deleted, 2, "{r:?}");
    assert!(other.list(&cal_url).await.unwrap().is_empty());
    assert!(svc.store().sync_items(DavCollection::Tasks, cal).unwrap().is_empty());

    other.delete(&cal_url, None).await.unwrap();
}
