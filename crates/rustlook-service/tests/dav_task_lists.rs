// SPDX-License-Identifier: GPL-3.0-or-later
//! Task lists over CalDAV against the Radicale from `scripts/test-dav-server.sh` (user ana).
//! Skipped without `RUSTLOOK_TEST_DAV`.

use rustlook_core::NewTask;
use rustlook_dav::Client;
use rustlook_secrets::MemorySecrets;
use rustlook_service::Service;
use std::sync::Arc;

#[tokio::test]
async fn lists_are_created_renamed_and_deleted_on_the_server() {
    let Ok(base) = std::env::var("RUSTLOOK_TEST_DAV") else {
        eprintln!("RUSTLOOK_TEST_DAV not set: test skipped");
        return;
    };
    let other = Client::new(&base, "ana", "secreto").unwrap();
    // The account needs something to discover.
    let first = format!("{base}/ana/listas{}/", std::process::id());
    other.create_task_list(&first, "Primera").await.unwrap();
    let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    let (acc, _) = svc.add_dav_account("Casa", &base, "ana", "secreto").await.unwrap();

    let list = svc.create_task_list("Casa & jardín", Some(acc.id)).await.unwrap().calendar;
    let url = list.calendar.remote_id.clone().unwrap();
    assert_eq!((list.events, list.dav_account_id), (false, Some(acc.id)));
    let find = async || other.discover().await.unwrap().into_iter().find(|c| c.url == url);
    let there = find().await.expect("list on the server");
    assert_eq!((there.name.as_str(), there.events, there.tasks), ("Casa & jardín", false, true));

    // Its tasks are uploaded, and the sync keeps the list.
    let task = NewTask { calendar_id: list.id, summary: "Regar".into(), ..Default::default() };
    let main = svc.store().add_task(&task).unwrap().task.uid;
    let tap = NewTask {
        parent_uid: Some(main.clone()),
        summary: "Arreglar el grifo".into(),
        labels: vec!["Fontanería, agua".into()],
        ..task.clone()
    };
    let tap = svc.store().add_task(&tap).unwrap().task.uid;
    let hose = NewTask { parent_uid: Some(main), depends_on: vec![tap], ..task };
    svc.store().add_task(&hose).unwrap();
    svc.sync_dav(acc.id).await.unwrap();
    assert_eq!(svc.store().task_list(list.id).unwrap().open, 3);
    assert_eq!(other.list(&url).await.unwrap().len(), 3);
    // Subtasks, dependencies and labels reach another computer.
    let there = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
    there.add_dav_account("Otro", &base, "ana", "secreto").await.unwrap();
    let relations = |s: &Service| {
        let lists = s.task_lists().unwrap();
        let of =
            |l: &&rustlook_core::TaskList| l.calendar.calendar.remote_id.as_ref() == Some(&url);
        let id = lists.iter().find(of).unwrap().calendar.id;
        let tasks = s.tasks(Some(id), None).unwrap().into_iter().map(|t| t.task);
        let mut v: Vec<_> = tasks.map(|t| (t.uid, t.parent_uid, t.depends_on, t.labels)).collect();
        v.sort();
        v
    };
    assert_eq!(relations(&there), relations(&svc));

    svc.rename_task_list(list.id, "Jardín").await.unwrap();
    assert_eq!(find().await.unwrap().name, "Jardín");
    svc.sync_dav(acc.id).await.unwrap();
    assert_eq!(svc.store().calendar(list.id).unwrap().calendar.name, "Jardín");

    svc.delete_task_list(list.id).await.unwrap();
    assert!(find().await.is_none());
    svc.sync_dav(acc.id).await.unwrap();
    assert!(svc.store().task_list(list.id).is_err());

    other.delete(&first, None).await.unwrap();
}
