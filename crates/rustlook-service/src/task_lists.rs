// SPDX-License-Identifier: GPL-3.0-or-later
//! Task lists: create, rename and delete them, here or on their CalDAV server.
//!
//! The server goes first: if it cannot be reached or refuses, nothing changes here.

use crate::{Error, Result, Service};
use rustlook_core::{Calendar, DavAccount, TaskList};
use rustlook_dav::{Client, Error as DavError};
use rustlook_i18n::tr;
use rustlook_store::{DavCollection, Store, task_list_name};

/// The server answers the same to a wrong password and to a list of someone else.
fn refused(e: DavError) -> Error {
    match e {
        DavError::Auth => Error::Action(
            tr("The server does not allow changing this group, or rejected the password.").into(),
        ),
        e => e.into(),
    }
}

impl Service {
    pub fn task_lists(&self) -> Result<Vec<TaskList>> {
        Ok(self.store().task_lists()?)
    }

    /// Accounts in which lists can be created. Google and Microsoft do not store tasks in the
    /// calendar.
    pub fn task_list_accounts(&self) -> Result<Vec<DavAccount>> {
        let accounts = self.dav_accounts()?;
        Ok(accounts.into_iter().filter(|a| a.mail_account_id.is_none()).collect())
    }

    /// Creates a list on this computer or, with `dav_account_id`, in that CalDAV account.
    pub async fn create_task_list(
        &self,
        name: &str,
        dav_account_id: Option<i64>,
    ) -> Result<TaskList> {
        let name = task_list_name(name)?;
        let Some(account_id) = dav_account_id else {
            let store = self.store();
            let id = store.add_task_list(name)?.id;
            return Ok(store.task_list(id)?);
        };
        let _guard = self.dav_sync.lock().await;
        let account = self.store().dav_account(account_id)?;
        if account.mail_account_id.is_some() {
            return Err(Error::Action(
                tr("Google and Microsoft do not store tasks in the calendar.").into(),
            ));
        }
        let client = self.password_client(&account).await?;
        let home = client.calendar_home().await?;
        let segment = format!("tasks-{:x}", chrono::Utc::now().timestamp_micros());
        let url = format!("{home}{segment}/");
        client.create_task_list(&url, name).await.map_err(refused)?;
        // As the server lists it, which is how the sync will look for it.
        let end = format!("/{segment}/");
        let found = client.discover().await?.into_iter().find(|c| c.url.ends_with(&end));
        let Some(found) = found.filter(|c| c.tasks) else {
            let _ = client.delete(&url, None).await;
            return Err(Error::Action(tr("The server does not accept task groups.").into()));
        };
        let store = self.store();
        let kind = DavCollection::Calendar;
        let id = store.ensure_dav_collection(kind, account_id, &found.url, name, None)?;
        store.set_calendar_components(id, found.events, true)?;
        Ok(store.task_list(id)?)
    }

    pub async fn rename_task_list(&self, id: i64, name: &str) -> Result<TaskList> {
        let name = task_list_name(name)?;
        let _guard = self.dav_sync.lock().await;
        let list = self.store().task_list(id)?.calendar;
        if let Some((client, url)) = self.list_on_server(&list).await? {
            client.rename_collection(&url, name).await.map_err(refused)?;
        }
        let store = self.store();
        store.rename_task_list(id, name)?;
        Ok(store.task_list(id)?)
    }

    /// Deletes the list with its tasks. Not if it is also a calendar: its events would go too.
    pub async fn delete_task_list(&self, id: i64) -> Result<()> {
        let _guard = self.dav_sync.lock().await;
        let list = self.store().task_list(id)?.calendar;
        if list.events {
            return Err(Error::Action(
                tr("This group is also a calendar with events, so it cannot be deleted from here.")
                    .into(),
            ));
        }
        if let Some((client, url)) = self.list_on_server(&list).await? {
            client.delete(&url, None).await.map_err(refused)?;
        }
        let store: &Store = &self.store();
        // Also what was pending to be deleted on the server.
        Ok(store.delete_dav_collection(DavCollection::Calendar, id)?)
    }

    /// Client and address of a list, if it is on a CalDAV server.
    async fn list_on_server(&self, list: &Calendar) -> Result<Option<(Client, String)>> {
        let (Some(account), Some(url)) = (list.dav_account_id, &list.calendar.remote_id) else {
            return Ok(None);
        };
        let account = self.store().dav_account(account)?;
        Ok(Some((self.password_client(&account).await?, url.clone())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlook_core::NewTask;
    use rustlook_secrets::MemorySecrets;
    use std::sync::Arc;

    #[tokio::test]
    async fn local_lists() {
        let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
        let personal = svc.task_lists().unwrap()[0].calendar.id;
        let list = svc.create_task_list("Compra", None).await.unwrap().calendar;
        assert_eq!((list.events, list.dav_account_id), (false, None));
        let task = NewTask { calendar_id: list.id, summary: "Pan".into(), ..Default::default() };
        let task = svc.store().add_task(&task).unwrap().id;
        assert_eq!(svc.tasks(Some(list.id), None).unwrap().len(), 1);
        assert!(svc.tasks(Some(personal), None).unwrap().is_empty());

        let renamed = svc.rename_task_list(list.id, "Súper").await.unwrap();
        assert_eq!((renamed.calendar.calendar.name.as_str(), renamed.open), ("Súper", 1));

        // "Personal" is also a calendar.
        assert!(matches!(svc.delete_task_list(personal).await, Err(Error::Action(_))));
        svc.delete_task_list(list.id).await.unwrap();
        assert!(svc.store().task(task).is_err());
        assert_eq!(svc.task_lists().unwrap().len(), 1);
        assert!(svc.delete_task_list(list.id).await.is_err());
    }
}
