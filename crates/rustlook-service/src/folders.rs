// SPDX-License-Identifier: GPL-3.0-or-later
//! Managing the folders of an account: create, rename, delete and empty the Trash. As in
//! `actions.rs`, first on the server and then locally.

use crate::bulk::CHUNK;
use crate::{Error, Result, Service};
use rustlook_core::{Account, Folder, FolderRole};
use rustlook_i18n::tr;
use rustlook_mail::MailClient;
use rustlook_mail::imap::RemoteFolder;

/// What deleting a folder takes with it, to ask before doing it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct FolderDeletion {
    /// Messages, including those of the subfolders.
    pub messages: i64,
    pub subfolders: usize,
    /// Rules that move mail to any of these folders; they are deleted too.
    pub rules: usize,
    /// The messages do not go to the Trash (it is already inside it, or there is no Trash).
    pub forever: bool,
}

/// Path of a folder as people read it (`Facturas/Año 2026`).
pub fn readable_path(f: &Folder) -> String {
    utf7_imap::decode_utf7_imap(f.path.clone())
}

fn invalid(message: &str) -> Error {
    Error::Invalid(rustlook_core::Error::Invalid(message.into()))
}

fn special() -> Error {
    invalid(tr("the account's special folders cannot be renamed or deleted"))
}

/// The name as the server wants it, or why it cannot be used.
fn encode_name(name: &str, delimiter: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid(tr("the folder needs a name")));
    }
    // `*` and `%` are wildcards when listing folders.
    if name.contains(delimiter) || name.contains(|c: char| c.is_control() || "*%".contains(c)) {
        return Err(invalid(tr("the folder name has characters that are not allowed")));
    }
    Ok(utf7_imap::encode_utf7_imap(name.to_string()))
}

/// What goes before the name of a top-level folder. Some servers (Courier, Cyrus) keep every
/// folder under INBOX.
pub(crate) fn root_prefix(remote: &[RemoteFolder], delimiter: &str) -> String {
    let prefix = format!("INBOX{delimiter}");
    let mut others = remote.iter().filter(|f| !f.path.eq_ignore_ascii_case("INBOX")).peekable();
    if others.peek().is_some() && others.all(|f| f.path.starts_with(&prefix)) {
        prefix
    } else {
        String::new()
    }
}

/// Does the folder already exist on the server?
fn taken(remote: &[RemoteFolder], path: &str) -> bool {
    path.eq_ignore_ascii_case("INBOX") || remote.iter().any(|f| f.path == path)
}

/// The folder and everything inside it, the deepest first (the order to delete them).
fn tree<'a>(remote: &'a [RemoteFolder], path: &str, delimiter: &str) -> Vec<&'a RemoteFolder> {
    let inside = format!("{path}{delimiter}");
    let mut out: Vec<_> =
        remote.iter().filter(|f| f.path == path || f.path.starts_with(&inside)).collect();
    out.sort_by_key(|f| std::cmp::Reverse(f.path.matches(delimiter).count()));
    out
}

/// Path of the Trash if deleting `path` should send its messages there.
fn trash_for<'a>(remote: &'a [RemoteFolder], path: &str, delimiter: &str) -> Option<&'a str> {
    let trash = remote.iter().find(|f| f.role == Some(FolderRole::Trash))?;
    (!path.starts_with(&format!("{}{delimiter}", trash.path))).then_some(trash.path.as_str())
}

/// Fails if the folder is no longer there, or if it has a special one inside.
fn check_tree(tree: &[&RemoteFolder]) -> Result<()> {
    if tree.iter().any(|f| f.role.is_some()) {
        return Err(special());
    }
    if tree.is_empty() {
        return Err(Error::Action(tr("the folder is no longer on the server").into()));
    }
    Ok(())
}

impl Service {
    async fn folder_connection(
        &self,
        account: &Account,
    ) -> Result<(MailClient, String, Vec<RemoteFolder>)> {
        let mut client = self.imap_connect(account).await?;
        let delimiter = client.delimiter().await?;
        let remote = client.list_folders().await?;
        Ok((client, delimiter, remote))
    }

    /// A folder that can be renamed or deleted, and its account.
    fn own_folder(&self, id: i64) -> Result<(Folder, Account)> {
        let (folder, account) = self.folder_and_account(id)?;
        if folder.role.is_some() {
            return Err(special());
        }
        Ok((folder, account))
    }

    fn folder_and_account(&self, id: i64) -> Result<(Folder, Account)> {
        let store = self.store();
        let folder = store.folder(id)?;
        let account = store.account(folder.account_id)?;
        Ok((folder, account))
    }

    /// Creates a folder at the top level or inside `parent`.
    pub async fn create_folder(
        &self,
        account_id: i64,
        parent: Option<i64>,
        name: &str,
    ) -> Result<Folder> {
        let (account, parent) = {
            let store = self.store();
            let account = store.account(account_id)?;
            (account, parent.map(|p| store.folder(p)).transpose()?)
        };
        if parent.as_ref().is_some_and(|p| p.account_id != account_id) {
            return Err(invalid(tr("the folder does not belong to that account")));
        }
        let _guard = self.folder_list.lock().await;
        let (mut client, delimiter, remote) = self.folder_connection(&account).await?;
        let name = encode_name(name, &delimiter)?;
        let path = match &parent {
            Some(p) => format!("{}{delimiter}{name}", p.path),
            None => format!("{}{name}", root_prefix(&remote, &delimiter)),
        };
        if taken(&remote, &path) {
            return Err(rustlook_store::Error::Conflict(utf7_imap::decode_utf7_imap(path)).into());
        }
        client.create_folder(&path).await?;
        if let Err(e) = client.subscribe(&path).await {
            tracing::debug!(path, error = %e, "SUBSCRIBE");
        }
        let created = self.store_listed(account_id, &mut client, &path).await?;
        let _ = client.logout().await;
        Ok(created)
    }

    /// Changes the name of a folder, which stays where it is with everything inside it.
    pub async fn rename_folder(&self, id: i64, name: &str) -> Result<Folder> {
        let (folder, account) = self.own_folder(id)?;
        let _guard = self.folder_list.lock().await;
        let (mut client, delimiter, remote) = self.folder_connection(&account).await?;
        let affected = tree(&remote, &folder.path, &delimiter);
        check_tree(&affected)?;
        let name = encode_name(name, &delimiter)?;
        let path = match folder.path.rsplit_once(delimiter.as_str()) {
            Some((parent, _)) => format!("{parent}{delimiter}{name}"),
            None => name,
        };
        if path == folder.path {
            return Ok(folder);
        }
        if taken(&remote, &path) {
            return Err(rustlook_store::Error::Conflict(utf7_imap::decode_utf7_imap(path)).into());
        }
        client.rename_folder(&folder.path, &path).await?;
        let renamed: Vec<(String, String)> = affected
            .iter()
            .map(|f| (f.path.clone(), format!("{path}{}", &f.path[folder.path.len()..])))
            .collect();
        self.store().rename_folder_paths(account.id, &renamed)?;
        // The server does not carry the subscriptions over to the new names.
        for (old, new) in &renamed {
            for r in [client.unsubscribe(old).await, client.subscribe(new).await] {
                if let Err(e) = r {
                    tracing::debug!(old, new, error = %e, "subscription");
                }
            }
        }
        let folder = self.store_listed(account.id, &mut client, &path).await?;
        let _ = client.logout().await;
        Ok(folder)
    }

    /// Saves the name and role with which the server lists a new or renamed folder.
    async fn store_listed(
        &self,
        account_id: i64,
        client: &mut MailClient,
        path: &str,
    ) -> Result<Folder> {
        let remote = client.list_folders().await?;
        let f = remote
            .iter()
            .find(|f| f.path == path)
            .ok_or_else(|| Error::Action(tr("the folder is no longer on the server").into()))?;
        let store = self.store();
        let id = store.upsert_folder(account_id, &f.path, &f.name, f.role)?;
        Ok(store.folder(id)?)
    }

    /// What [`delete_folder`](Self::delete_folder) would take with it. Fails if the folder cannot
    /// be deleted.
    pub async fn folder_deletion(&self, id: i64) -> Result<FolderDeletion> {
        let (folder, account) = self.own_folder(id)?;
        let (client, delimiter, remote) = self.folder_connection(&account).await?;
        let _ = client.logout().await;
        let affected = tree(&remote, &folder.path, &delimiter);
        check_tree(&affected)?;
        let store = self.store();
        let local: Vec<Folder> = store
            .folders(account.id)?
            .into_iter()
            .filter(|l| affected.iter().any(|f| f.path == l.path))
            .collect();
        let rules = store.rules()?;
        let to_these = |r: &&rustlook_core::Rule| {
            r.rule.target_folder_id.is_some_and(|t| local.iter().any(|l| l.id == t))
        };
        Ok(FolderDeletion {
            messages: local.iter().map(|l| l.total_count).sum(),
            subfolders: affected.len() - 1,
            rules: rules.iter().filter(to_these).count(),
            forever: trash_for(&remote, &folder.path, &delimiter).is_none(),
        })
    }

    /// Deletes a folder and its subfolders. Their messages go to the Trash, or are deleted
    /// permanently if the folder is already inside it (or there is no Trash).
    pub async fn delete_folder(&self, id: i64) -> Result<()> {
        let (folder, account) = self.own_folder(id)?;
        let _guard = self.folder_list.lock().await;
        let (mut client, delimiter, remote) = self.folder_connection(&account).await?;
        let affected = tree(&remote, &folder.path, &delimiter);
        check_tree(&affected)?;
        let trash = trash_for(&remote, &folder.path, &delimiter);
        for f in affected {
            self.delete_one(account.id, &mut client, f, trash).await?;
        }
        let _ = client.logout().await;
        Ok(())
    }

    async fn delete_one(
        &self,
        account_id: i64,
        client: &mut MailClient,
        f: &RemoteFolder,
        trash: Option<&str>,
    ) -> Result<()> {
        if f.selectable
            && let Some(trash) = trash
        {
            // What the server has, which may be more than what has been downloaded.
            let status = client.select(&f.path).await?;
            let uids: Vec<u32> =
                client.uids_and_flags(&status).await?.into_iter().map(|(uid, _)| uid).collect();
            for chunk in uids.chunks(CHUNK) {
                client.move_messages(chunk, trash).await?;
            }
            // Some servers do not let the selected folder be deleted. Selecting another one also
            // tells whether everything has left.
            if client.select(&f.path).await?.exists > 0 {
                return Err(Error::Action(
                    tr("the folder still has messages, so it has not been deleted").into(),
                ));
            }
            client.select("INBOX").await?;
        }
        if let Err(e) = client.delete_folder(&f.path).await {
            // A folder that only holds others may disappear with the last of them.
            if f.selectable {
                return Err(e.into());
            }
            tracing::debug!(path = f.path, error = %e, "DELETE");
        }
        if let Err(e) = client.unsubscribe(&f.path).await {
            tracing::debug!(path = f.path, error = %e, "UNSUBSCRIBE");
        }
        let store = self.store();
        let local = store.folders(account_id)?.into_iter().find(|l| l.path == f.path);
        if let Some(l) = local {
            store.delete_folder(l.id)?;
        }
        Ok(())
    }

    /// Deletes permanently everything in the Trash or Junk, including its subfolders. Returns how
    /// many messages it had, without counting those of the subfolders.
    pub async fn empty_folder(&self, id: i64) -> Result<usize> {
        let (folder, account) = self.folder_and_account(id)?;
        if !matches!(folder.role, Some(FolderRole::Trash | FolderRole::Junk)) {
            return Err(invalid(tr("only the Trash and Junk can be emptied")));
        }
        let _guard = self.folder_list.lock().await;
        let (mut client, delimiter, remote) = self.folder_connection(&account).await?;
        let affected = tree(&remote, &folder.path, &delimiter);
        let inside: Vec<_> = affected.into_iter().filter(|f| f.path != folder.path).collect();
        if inside.iter().any(|f| f.role.is_some()) {
            return Err(special());
        }
        let status = client.select(&folder.path).await?;
        let uids: Vec<u32> =
            client.uids_and_flags(&status).await?.into_iter().map(|(uid, _)| uid).collect();
        for chunk in uids.chunks(CHUNK) {
            client.delete_messages(chunk).await?;
        }
        self.store().clear_folder(folder.id)?;
        for f in inside {
            self.delete_one(account.id, &mut client, f, None).await?;
        }
        let _ = client.logout().await;
        Ok(uids.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(paths: &[&str]) -> Vec<RemoteFolder> {
        let folder = |p: &&str| RemoteFolder {
            path: p.to_string(),
            name: p.to_string(),
            role: (*p == "Trash").then_some(FolderRole::Trash),
            selectable: true,
        };
        paths.iter().map(folder).collect()
    }

    #[test]
    fn names() {
        assert_eq!(encode_name(" Año & más ", "/").unwrap(), "A&APE-o &- m&AOE-s");
        for bad in ["", "  ", "a/b", "a*", "50%", "a\nb"] {
            assert!(encode_name(bad, "/").is_err(), "{bad:?}");
        }
        assert!(encode_name("a/b", ".").is_ok());
    }

    #[test]
    fn top_level_prefix() {
        assert_eq!(root_prefix(&remote(&["INBOX", "INBOX.Sent"]), "."), "INBOX.");
        assert_eq!(root_prefix(&remote(&["INBOX", "INBOX.A", "Sent"]), "."), "");
        assert_eq!(root_prefix(&remote(&["INBOX"]), "."), "");
    }

    #[test]
    fn trees_and_trash() {
        let r = remote(&["A", "A/B", "A/B/C", "A.x", "AB", "Trash", "Trash/Old"]);
        let paths: Vec<_> = tree(&r, "A", "/").iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["A/B/C", "A/B", "A"]);
        assert_eq!(trash_for(&r, "A", "/"), Some("Trash"));
        assert_eq!(trash_for(&r, "Trash/Old", "/"), None);
        assert_eq!(trash_for(&r[..5], "A", "/"), None);
    }
}
