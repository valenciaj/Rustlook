// SPDX-License-Identifier: GPL-3.0-or-later
//! Export mail to files: mbox (one per folder, with the state of the messages) or .eml (one per
//! message, exactly as it was received).
//!
//! Everything goes in a new file or folder inside the one that is chosen, so nothing that was
//! there is ever overwritten. If the export fails or is cancelled, what it had written is removed:
//! half an export could be taken for a whole one.

use crate::folders::readable_path;
use crate::{Error, Result, Service};
use rustlook_core::{Folder, MessageSummary};
use rustlook_i18n::{tr, trf};
use rustlook_import::mbox::{MboxState, write_message};
use rustlook_mail::imap::ImapClient;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// Messages looked at together, to download at once those that are not on this computer.
const BATCH: usize = 50;
/// Limit of what a batch downloads, unless a single message is bigger.
const BATCH_BYTES: i64 = 16 * 1024 * 1024;
/// Consecutive failures of the server after which it is not asked again.
const MAX_CONSECUTIVE_FAILURES: usize = 3;
/// Limit of a file name without its extension, in characters and in bytes: file systems do not
/// accept more than 255 bytes.
const MAX_NAME_CHARS: usize = 80;
const MAX_NAME_BYTES: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Mbox,
    Eml,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportSource {
    Messages(Vec<i64>),
    Folder { id: i64, subfolders: bool },
    Account(i64),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ExportReport {
    /// The file or folder created. `None` if nothing was exported.
    pub path: Option<PathBuf>,
    /// Mail folders with at least one message exported.
    pub folders: usize,
    pub exported: usize,
    pub failed: usize,
    /// Reasons, without repetitions.
    pub errors: Vec<String>,
    pub cancelled: bool,
}

impl ExportReport {
    fn fail(&mut self, reason: &str) {
        self.failed += 1;
        if !self.errors.iter().any(|e| e == reason) {
            self.errors.push(reason.into());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportProgress {
    /// Mail folder (levels separated by `/`); empty when exporting chosen messages.
    pub folder: String,
    pub done: usize,
    pub total: usize,
}

/// Messages that go together: in an mbox or in a directory.
struct Group {
    /// Names under the root of the export. Empty: the root itself.
    levels: Vec<String>,
    ids: Vec<i64>,
}

struct Plan {
    /// Name of what is created.
    name: String,
    /// Several groups, or one that is not the root.
    tree: bool,
    groups: Vec<Group>,
}

/// Text as a file name without extension, valid in every system. Empty if nothing is left.
pub fn file_name(text: &str) -> String {
    // Marks that change the direction of the text could disguise the name.
    let hidden = |c: char| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    let clean: String = text
        .chars()
        .filter(|c| !hidden(*c))
        .map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { ' ' } else { c })
        .take(MAX_NAME_CHARS)
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = &clean[..clean.floor_char_boundary(MAX_NAME_BYTES)];
    let clean = clean.trim_matches(['.', ' ']);
    // Devices in Windows, whatever the extension.
    let stem = clean.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |p: &str| {
        stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
    };
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
    {
        return format!("_{clean}");
    }
    clean.to_string()
}

fn name_or(text: &str, other: &str) -> String {
    let name = file_name(text);
    if name.is_empty() { other.into() } else { name }
}

/// The server's level separator, which is not stored: what goes before the name of a folder that
/// is inside another one.
fn delimiter(folders: &[Folder]) -> Option<char> {
    folders.iter().find_map(|f| readable_path(f).strip_suffix(&f.name)?.chars().next_back())
}

/// Levels of a folder, readable and as in the server.
fn levels(f: &Folder, delimiter: Option<char>) -> Vec<String> {
    let path = readable_path(f);
    match delimiter {
        Some(d) => path.split(d).filter(|l| !l.is_empty()).map(String::from).collect(),
        None => vec![path],
    }
}

/// Creates something with that name, or with a number if it exists.
fn create_new<T>(
    dir: &Path,
    name: &str,
    extension: &str,
    create: impl Fn(&Path) -> std::io::Result<T>,
) -> Result<(PathBuf, T)> {
    let mut n = 1;
    loop {
        let numbered = if n == 1 { String::new() } else { format!(" ({n})") };
        let path = dir.join(format!("{name}{numbered}{extension}"));
        match create(&path) {
            Ok(t) => return Ok((path, t)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(write_error(&path, &e)),
        }
    }
}

fn write_error(path: &Path, e: &std::io::Error) -> Error {
    Error::Action(trf!("could not write {path}: {e}", path = path.display(), e = e))
}

/// Connection to download the messages of an account that are not on this computer.
#[derive(Default)]
struct Remote {
    client: Option<ImapClient>,
    /// Failures in a row.
    failures: usize,
    error: String,
}

/// Where the messages of a group are written.
enum Target {
    Mbox { path: PathBuf, file: BufWriter<File> },
    Dir(PathBuf),
}

impl Target {
    fn write(&mut self, m: &MessageSummary, keywords: Vec<String>, raw: &[u8]) -> Result<()> {
        match self {
            Target::Mbox { path, file } => {
                let state = MboxState {
                    sender: m.from.as_ref().map(|a| a.email.as_str()),
                    date: m.date,
                    seen: m.flags.seen,
                    answered: m.flags.answered,
                    flagged: m.flags.flagged,
                    draft: m.flags.draft,
                    keywords,
                };
                write_message(file, raw, &state).map_err(|e| write_error(path, &e))
            }
            Target::Dir(dir) => {
                let date = m.date.with_timezone(&chrono::Local).format("%Y-%m-%d %H.%M");
                let name = format!("{date} {}", name_or(&m.subject, tr("(no subject)")));
                let (path, mut file) = create_new(dir, &name, ".eml", |p| File::create_new(p))?;
                file.write_all(raw).map_err(|e| write_error(&path, &e))?;
                // So that they can be sorted by date; not every file system allows it.
                let _ = file.set_modified(m.date.into());
                Ok(())
            }
        }
    }

    fn finish(self) -> Result<()> {
        match self {
            Target::Mbox { path, file } => {
                let file = file.into_inner().map_err(|e| write_error(&path, e.error()))?;
                file.sync_all().map_err(|e| write_error(&path, &e))
            }
            Target::Dir(_) => Ok(()),
        }
    }
}

impl Service {
    fn export_plan(&self, source: &ExportSource) -> Result<Plan> {
        let store = self.store();
        let group = |f: &Folder, levels: Vec<String>| -> Result<Group> {
            let levels = levels.iter().map(|l| name_or(l, "_")).collect();
            Ok(Group { levels, ids: store.folder_message_ids(f.id)? })
        };
        let mut plan = match source {
            ExportSource::Messages(ids) => {
                let mut found = Vec::new();
                for id in ids {
                    // If one is no longer there, it is counted when its turn comes.
                    found.push((store.message(*id).ok(), *id));
                }
                found.sort_by_key(|(m, id)| (m.as_ref().map(|m| m.date), *id));
                found.dedup_by_key(|(_, id)| *id);
                let name = match found.as_slice() {
                    [(Some(m), _)] => name_or(&m.subject, tr("(no subject)")),
                    _ => tr("Messages").into(),
                };
                let ids = found.into_iter().map(|(_, id)| id).collect();
                Plan { name, tree: false, groups: vec![Group { levels: vec![], ids }] }
            }
            ExportSource::Folder { id, subfolders } => {
                let folder = store.folder(*id)?;
                let mut plan = Plan {
                    name: name_or(&folder.name, "_"),
                    tree: false,
                    groups: vec![group(&folder, vec![])?],
                };
                if *subfolders {
                    let all = store.folders(folder.account_id)?;
                    let delimiter = delimiter(&all);
                    let top = levels(&folder, delimiter);
                    for f in all.iter().filter(|f| f.id != folder.id) {
                        if let Some(rest) = levels(f, delimiter).strip_prefix(top.as_slice())
                            && !rest.is_empty()
                        {
                            plan.groups.push(group(f, rest.to_vec())?);
                            plan.tree = true;
                        }
                    }
                }
                plan
            }
            ExportSource::Account(id) => {
                let account = store.account(*id)?;
                let all = store.folders(*id)?;
                let delimiter = delimiter(&all);
                let groups = all.iter().map(|f| group(f, levels(f, delimiter)));
                Plan {
                    name: name_or(&account.email, "_"),
                    tree: true,
                    groups: groups.collect::<Result<_>>()?,
                }
            }
        };
        plan.groups.retain(|g| !g.ids.is_empty());
        if plan.groups.is_empty() {
            return Err(Error::Action(tr("there is no mail to export").into()));
        }
        Ok(plan)
    }

    /// Does the folder have others inside?
    pub fn has_subfolders(&self, folder_id: i64) -> Result<bool> {
        let store = self.store();
        let folder = store.folder(folder_id)?;
        let all = store.folders(folder.account_id)?;
        let delimiter = delimiter(&all);
        let top = levels(&folder, delimiter);
        Ok(all.iter().any(|f| f.id != folder.id && levels(f, delimiter).starts_with(&top)))
    }

    /// Exports mail to a new file or folder inside `dir`. `progress` returns whether to go on.
    pub async fn export_mail(
        &self,
        source: &ExportSource,
        format: ExportFormat,
        dir: &Path,
        progress: &(dyn Fn(ExportProgress) -> bool + Send + Sync),
    ) -> Result<ExportReport> {
        if !dir.is_dir() {
            return Err(Error::Action(trf!("the folder {} does not exist", dir.display())));
        }
        let plan = self.export_plan(source)?;
        let single_file = format == ExportFormat::Mbox && !plan.tree;
        let (root, file) = if single_file {
            create_new(dir, &plan.name, ".mbox", |p| File::create_new(p).map(Some))?
        } else {
            create_new(dir, &plan.name, "", |p| std::fs::create_dir(p).map(|()| None))?
        };
        let mut report = ExportReport::default();
        let mut remotes = HashMap::new();
        let done =
            self.export_groups(&plan, format, &root, file, &mut remotes, &mut report, progress);
        let done = done.await;
        for client in remotes.into_values().filter_map(|r: Remote| r.client) {
            let _ = client.logout().await;
        }
        if done.is_ok() && !report.cancelled && report.exported > 0 {
            tracing::info!(exported = report.exported, failed = report.failed, "export finished");
            report.path = Some(root);
            return Ok(report);
        }
        // It was created just now, by us.
        let removed =
            if single_file { std::fs::remove_file(&root) } else { std::fs::remove_dir_all(&root) };
        if let Err(e) = removed {
            tracing::warn!(path = %root.display(), error = %e, "unfinished export not removed");
        }
        done?;
        if report.cancelled {
            report.exported = 0;
            report.folders = 0;
        }
        Ok(report)
    }

    #[allow(clippy::too_many_arguments)]
    async fn export_groups(
        &self,
        plan: &Plan,
        format: ExportFormat,
        root: &Path,
        mut root_file: Option<File>,
        remotes: &mut HashMap<i64, Remote>,
        report: &mut ExportReport,
        progress: &(dyn Fn(ExportProgress) -> bool + Send + Sync),
    ) -> Result<()> {
        let total = plan.groups.iter().map(|g| g.ids.len()).sum();
        let mut done = 0;
        for group in &plan.groups {
            let before = report.exported;
            let mut target = open_target(plan, group, format, root, root_file.take())?;
            let mut left = group.ids.as_slice();
            while !left.is_empty() {
                let folder = group.levels.join("/");
                if !progress(ExportProgress { folder, done, total }) {
                    report.cancelled = true;
                    return Ok(());
                }
                let (batch, rest) = left.split_at(self.export_batch(left)?);
                self.export_batch_to(batch, &mut target, remotes, report).await?;
                left = rest;
                done += batch.len();
            }
            target.finish()?;
            report.folders += usize::from(report.exported > before);
        }
        progress(ExportProgress { folder: String::new(), done, total });
        Ok(())
    }

    /// How many of these messages go in the next batch.
    fn export_batch(&self, ids: &[i64]) -> Result<usize> {
        let store = self.store();
        let mut bytes = 0;
        for (n, id) in ids.iter().take(BATCH).enumerate() {
            if store.has_message_raw(*id)? {
                continue;
            }
            bytes += store.message(*id).map_or(0, |m| m.size);
            if n > 0 && bytes > BATCH_BYTES {
                return Ok(n);
            }
        }
        Ok(ids.len().min(BATCH))
    }

    async fn export_batch_to(
        &self,
        ids: &[i64],
        target: &mut Target,
        remotes: &mut HashMap<i64, Remote>,
        report: &mut ExportReport,
    ) -> Result<()> {
        let mut messages = Vec::with_capacity(ids.len());
        let mut missing: HashMap<i64, Vec<MessageSummary>> = HashMap::new();
        for id in ids {
            let store = self.store();
            match store.message(*id) {
                Ok(m) => {
                    if !store.has_message_raw(*id)? {
                        missing.entry(m.folder_id).or_default().push(m.clone());
                    }
                    messages.push(m);
                }
                // Moved or deleted meanwhile.
                Err(rustlook_store::Error::NotFound) => {
                    report.fail(tr("the message is no longer there"));
                }
                Err(e) => return Err(e.into()),
            }
        }
        let mut downloaded = HashMap::new();
        for (folder_id, list) in missing {
            self.export_download(folder_id, &list, remotes, &mut downloaded).await?;
        }
        for m in messages {
            let (local, keywords) = {
                let store = self.store();
                (store.message_raw(m.id)?, store.message_keywords(m.id)?)
            };
            let raw = match local {
                Some(raw) => Ok(raw),
                None => downloaded
                    .remove(&m.id)
                    .unwrap_or_else(|| Err(tr("the message is no longer on the server").into())),
            };
            match raw {
                Ok(raw) => {
                    target.write(&m, keywords.into_iter().collect(), &raw)?;
                    report.exported += 1;
                }
                Err(reason) => report.fail(&reason),
            }
        }
        Ok(())
    }

    /// Asks the server for messages of one folder. Each one ends up in `out`, with its content or
    /// the reason why there is none; those the server no longer has are left out.
    async fn export_download(
        &self,
        folder_id: i64,
        messages: &[MessageSummary],
        remotes: &mut HashMap<i64, Remote>,
        out: &mut HashMap<i64, std::result::Result<Vec<u8>, String>>,
    ) -> Result<()> {
        let (account, path) = {
            let store = self.store();
            let folder = store.folder(folder_id)?;
            (store.account(folder.account_id)?, folder.path)
        };
        let remote = remotes.entry(account.id).or_default();
        if remote.failures < MAX_CONSECUTIVE_FAILURES {
            let mut client = remote.client.take();
            let found = async {
                let mut c = match client.take() {
                    Some(c) => c,
                    None => self.imap_connect(&account).await?,
                };
                c.select(&path).await?;
                let uids: Vec<u32> = messages.iter().map(|m| m.uid).collect();
                let found = c.fetch_messages(&uids).await?;
                Ok::<_, Error>((c, found))
            };
            match found.await {
                Ok((c, found)) => {
                    *remote = Remote { client: Some(c), ..Default::default() };
                    for f in found {
                        // If the server has renumbered the folder, it may be another message.
                        let same = |m: &&MessageSummary| {
                            m.uid == f.uid
                                && (f.message_id.is_none() || f.message_id == m.message_id)
                        };
                        if let (Some(m), Some(raw)) = (messages.iter().find(same), &f.raw) {
                            out.insert(m.id, Ok(raw.clone()));
                        }
                    }
                    return Ok(());
                }
                Err(e) => {
                    tracing::warn!(error = %e, "could not download messages to export");
                    remote.failures += 1;
                    remote.error = e.to_string();
                }
            }
        }
        out.extend(messages.iter().map(|m| (m.id, Err(remote.error.clone()))));
        Ok(())
    }

    /// Saves one message as it was received, in a file that is replaced if it exists.
    pub async fn save_message(&self, message_id: i64, path: &Path) -> Result<()> {
        let (m, local) = {
            let store = self.store();
            (store.message(message_id)?, store.message_raw(message_id)?)
        };
        let raw = match local {
            Some(raw) => raw,
            None => {
                let (mut remotes, mut out) = (HashMap::new(), HashMap::new());
                let folder = m.folder_id;
                self.export_download(folder, &[m], &mut remotes, &mut out).await?;
                for client in remotes.into_values().filter_map(|r| r.client) {
                    let _ = client.logout().await;
                }
                out.remove(&message_id)
                    .unwrap_or_else(|| Err(tr("the message is no longer on the server").into()))
                    .map_err(Error::Action)?
            }
        };
        std::fs::write(path, raw).map_err(|e| write_error(path, &e))
    }
}

/// Creates the file or the directory for a group.
fn open_target(
    plan: &Plan,
    group: &Group,
    format: ExportFormat,
    root: &Path,
    root_file: Option<File>,
) -> Result<Target> {
    if let Some(file) = root_file {
        return Ok(Target::Mbox { path: root.into(), file: BufWriter::new(file) });
    }
    let (dirs, name) = match (format, group.levels.split_last()) {
        (ExportFormat::Eml, _) => (group.levels.as_slice(), ""),
        (ExportFormat::Mbox, Some((name, dirs))) => (dirs, name.as_str()),
        // The folder itself, next to the ones inside it.
        (ExportFormat::Mbox, None) => (&[][..], plan.name.as_str()),
    };
    let dir = dirs.iter().fold(root.to_path_buf(), |d, l| d.join(l));
    std::fs::create_dir_all(&dir).map_err(|e| write_error(&dir, &e))?;
    if format == ExportFormat::Eml {
        return Ok(Target::Dir(dir));
    }
    let (path, file) = create_new(&dir, name, ".mbox", |p| File::create_new(p))?;
    Ok(Target::Mbox { path, file: BufWriter::new(file) })
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;
