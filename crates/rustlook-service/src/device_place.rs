// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the devices leave the files they sync: a mail folder, a folder on disk or the S3
//! bucket. Each file has only one writer, so nobody has to wait for anybody.

use crate::folders::root_prefix;
use crate::{Error, Result, Service};
use base64::Engine;
use chrono::Utc;
use rustlook_core::FolderRole;
use rustlook_core::config::{DeviceSyncConfig, SyncPlace};
use rustlook_i18n::tr;
use rustlook_mail::MailClient;
use rustlook_mail::imap::DEVICE_SYNC_FOLDER;
use rustlook_s3::{Client, Meta};
use std::collections::HashMap;
use std::path::PathBuf;

/// Ending of the files, to leave alone any other in the same folder.
pub(crate) const ENDING: &str = ".rlsync";

/// A file in the place. `version` changes with its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Remote {
    pub name: String,
    pub version: String,
}

pub(crate) enum Place {
    Folder(PathBuf),
    S3 { client: Box<Client>, prefix: String },
    Mail(Box<Mailbox>),
}

pub(crate) struct Mailbox {
    client: MailClient,
    path: String,
    /// In Gmail, where to move the old files to get rid of them.
    trash: Option<String>,
    from: String,
    /// Messages of each file, oldest first: more than one if a device was cut off while
    /// replacing it.
    uids: HashMap<String, Vec<u32>>,
}

/// Line of base64 in a message.
const LINE: usize = 76;

/// The message that carries a file. The subject has its name, to list them without downloading.
fn wrap(from: &str, name: &str, data: &[u8]) -> Vec<u8> {
    let data = base64::engine::general_purpose::STANDARD.encode(data);
    let mut out = format!(
        "From: Rustlook <{from}>\r\nTo: <{from}>\r\nDate: {}\r\n\
         Subject: Rustlook sync, do not delete [{name}]\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"rustlook-sync\"\r\n\r\n\
         --rustlook-sync\r\nContent-Type: text/plain; charset=us-ascii\r\n\r\n\
         Rustlook keeps here, encrypted, the settings that your devices share.\r\n\
         If you delete this folder, they will create it again.\r\n\
         --rustlook-sync\r\nContent-Type: application/octet-stream\r\n\
         Content-Disposition: attachment; filename=\"{name}\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n",
        Utc::now().to_rfc2822()
    );
    let mut rest = data.as_str();
    while !rest.is_empty() {
        let (line, after) = rest.split_at(rest.len().min(LINE));
        out.push_str(line);
        out.push_str("\r\n");
        rest = after;
    }
    out.push_str("--rustlook-sync--\r\n");
    out.into_bytes()
}

/// Name of the file in the subject of a message.
fn name_in(subject: &str) -> Option<&str> {
    let (_, name) = subject.strip_suffix(']')?.rsplit_once('[')?;
    name.ends_with(ENDING).then_some(name)
}

impl Mailbox {
    async fn open(mut client: MailClient, from: String) -> Result<Self> {
        let delimiter = client.delimiter().await?;
        let folders = client.list_folders().await?;
        let path = format!("{}{DEVICE_SYNC_FOLDER}", root_prefix(&folders, &delimiter));
        if client.select(&path).await.is_err() {
            client.create_folder(&path).await?;
        }
        let trash = folders.into_iter().find(|f| f.role == Some(FolderRole::Trash));
        let trash = if client.is_gmail().await? { trash.map(|f| f.path) } else { None };
        Ok(Self { client, path, trash, from, uids: HashMap::new() })
    }

    async fn list(&mut self) -> Result<Vec<Remote>> {
        let status = self.client.select(&self.path).await?;
        self.uids.clear();
        for (uid, subject) in self.client.subjects(&status).await? {
            if let Some(name) = name_in(&subject) {
                self.uids.entry(name.into()).or_default().push(uid);
            }
        }
        let version = |uids: &mut Vec<u32>| {
            uids.sort_unstable();
            format!("{}.{}", status.uidvalidity, uids[uids.len() - 1])
        };
        let files = self.uids.iter_mut();
        Ok(files.map(|(n, uids)| Remote { name: n.clone(), version: version(uids) }).collect())
    }

    async fn remove(&mut self, uids: &[u32]) -> Result<()> {
        match &self.trash {
            Some(trash) => self.client.move_messages(uids, trash).await?,
            None => self.client.delete_messages(uids).await?,
        }
        Ok(())
    }
}

impl Place {
    pub async fn list(&mut self) -> Result<Vec<Remote>> {
        let mut files = match self {
            Place::Folder(dir) => {
                let mut out = Vec::new();
                let mut entries = tokio::fs::read_dir(dir).await?;
                while let Some(e) = entries.next_entry().await? {
                    let Ok(name) = e.file_name().into_string() else { continue };
                    if !name.ends_with(ENDING) {
                        continue;
                    }
                    let Ok(m) = e.metadata().await else { continue };
                    let time = m.modified()?.duration_since(std::time::UNIX_EPOCH);
                    let time = time.unwrap_or_default().as_nanos();
                    out.push(Remote { name, version: format!("{time}.{}", m.len()) });
                }
                out
            }
            Place::S3 { client, prefix } => {
                let files = client.list(prefix).await?.into_iter();
                let name = |key: &str| Some(key.strip_prefix(prefix.as_str())?.to_string());
                files.filter_map(|(k, version)| Some(Remote { name: name(&k)?, version })).collect()
            }
            Place::Mail(m) => m.list().await?,
        };
        files.retain(|f| f.name.ends_with(ENDING));
        files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(files)
    }

    /// Content of a file that was in the list; `None` if it no longer is.
    pub async fn get(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        match self {
            Place::Folder(dir) => match tokio::fs::read(dir.join(name)).await {
                Ok(data) => Ok(Some(data)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            },
            Place::S3 { client, prefix } => {
                match client.get(&format!("{prefix}{name}"), 10 * 1024 * 1024).await {
                    Ok(data) => Ok(Some(data)),
                    Err(rustlook_s3::Error::NotFound) => Ok(None),
                    Err(e) => Err(e.into()),
                }
            }
            Place::Mail(m) => {
                let Some(uid) = m.uids.get(name).and_then(|u| u.last()) else { return Ok(None) };
                let message = m.client.fetch_messages(&[*uid]).await?.pop();
                Ok(message.and_then(|m| m.attachments.into_iter().next()).map(|a| a.data))
            }
        }
    }

    pub async fn put(&mut self, name: &str, data: Vec<u8>) -> Result<()> {
        match self {
            Place::Folder(dir) => {
                // Whole or not at all: another program may be reading the folder.
                let temp = dir.join(format!(".{name}.tmp"));
                tokio::fs::write(&temp, data).await?;
                tokio::fs::rename(&temp, dir.join(name)).await?;
            }
            Place::S3 { client, prefix } => {
                let meta = Meta { content_type: "application/octet-stream", download_as: None };
                client.put(&format!("{prefix}{name}"), data, &meta).await?;
            }
            Place::Mail(m) => {
                let raw = wrap(&m.from, name, &data);
                m.client.append(&m.path, Some("(\\Seen)"), &raw).await?;
                let old = m.uids.remove(name).unwrap_or_default();
                m.remove(&old).await?;
            }
        }
        Ok(())
    }

    pub async fn delete(&mut self, name: &str) -> Result<()> {
        match self {
            Place::Folder(dir) => match tokio::fs::remove_file(dir.join(name)).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
            Place::S3 { client, prefix } => client.delete(&format!("{prefix}{name}")).await?,
            Place::Mail(m) => {
                let uids = m.uids.remove(name).unwrap_or_default();
                m.remove(&uids).await?;
            }
        }
        Ok(())
    }

    pub async fn close(self) {
        if let Place::Mail(m) = self {
            let _ = m.client.logout().await;
        }
    }
}

impl Service {
    pub(crate) async fn open_place(&self, c: &DeviceSyncConfig) -> Result<Place> {
        match c.place {
            SyncPlace::Folder => {
                let dir = PathBuf::from(&c.folder);
                // Not created: it may be on a disk that is not connected.
                if c.folder.is_empty() || !dir.is_dir() {
                    let text = tr("the folder to sync the devices is not there");
                    return Err(Error::Action(text.into()));
                }
                Ok(Place::Folder(dir))
            }
            SyncPlace::S3 => {
                let storage = self.settings().storage;
                let client = self.storage_client(&storage, None).await?;
                Ok(Place::S3 {
                    client: Box::new(client),
                    prefix: format!("{}devices/", storage.key_prefix()),
                })
            }
            SyncPlace::Mail => {
                let accounts = self.store().accounts()?;
                let account =
                    accounts.into_iter().find(|a| a.email.eq_ignore_ascii_case(&c.account));
                let account = account.ok_or_else(|| {
                    Error::Action(tr("the mail account to sync the devices is not here").into())
                })?;
                let client = self.imap_connect(&account).await?;
                Ok(Place::Mail(Box::new(Mailbox::open(client, account.email).await?)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_travel_in_messages() {
        let data: Vec<u8> = (0..=255).cycle().take(5000).collect();
        let raw = wrap("ana@example.com", "g.a.mail.rlsync", &data);
        let m = rustlook_mail::parse::parse_message(1, Default::default(), 0, None, &raw);
        assert_eq!(name_in(&m.subject), Some("g.a.mail.rlsync"));
        assert_eq!((m.attachments.len(), &m.attachments[0].data), (1, &data));
        assert!(raw.split(|b| *b == b'\n').all(|l| l.len() <= 78));
        assert_eq!(name_in("Re: hola [x]"), None);
    }
}
