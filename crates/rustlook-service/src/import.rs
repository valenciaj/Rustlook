// SPDX-License-Identifier: GPL-3.0-or-later
//! Import mail from Thunderbird (mbox, profiles), Maildir and Outlook (PST).
//!
//! Messages are uploaded with IMAP APPEND to an account, under the folder
//! `[import] root_folder` and with the same tree as the source. That way they end up
//! on the server (and on other computers) and the normal sync downloads them.

use crate::{Result, Service};
use rustlook_i18n::{tr, trf};
use rustlook_import::SourceFolder;
pub use rustlook_import::{SourceKind, ThunderbirdProfile};
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Consecutive upload failures after which the folder is abandoned (cannot be created, quota
/// full...).
const MAX_CONSECUTIVE_FAILURES: usize = 10;

/// Result of an import.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    /// Source folders with at least one message.
    pub folders: usize,
    /// Messages uploaded.
    pub imported: usize,
    /// Skipped because their Message-ID was already in the account.
    pub duplicates: usize,
    /// Skipped because they were deleted in the source.
    pub deleted: usize,
    /// Unreadable, or rejected by the server.
    pub failed: usize,
    /// Folders left halfway because the server would not accept their messages, with the reason.
    pub skipped_folders: Vec<String>,
}

/// How far the import has got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportProgress {
    /// Source folder (levels separated by `/`).
    pub folder: String,
    /// Folder number (from 1) and total.
    pub folder_index: usize,
    pub folder_count: usize,
    /// Messages looked at so far in total.
    pub messages: usize,
}

/// Source folder with its destination in the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedFolder {
    /// In the source, levels separated by `/`.
    pub source: String,
    /// In the account, levels separated by `/`.
    pub target: String,
}

/// Levels of the destination folder.
fn target_levels(root: &str, source: &[String]) -> Vec<String> {
    let mut levels: Vec<String> =
        root.split('/').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    levels.extend(source.iter().cloned());
    if levels.is_empty() {
        levels.push(tr("Imported").into());
    }
    levels
}

/// Removes the server's level separators from the name.
fn clean_level(level: &str, delimiter: &str) -> String {
    let mut s = level.trim().to_string();
    for d in [delimiter, "/"] {
        if !d.is_empty() {
            s = s.replace(d, "_");
        }
    }
    if s.is_empty() { "_".into() } else { s }
}

fn imap_flags(m: &rustlook_import::MboxMessage) -> Option<String> {
    let mut f: Vec<&str> = Vec::new();
    for (on, name) in [
        (m.seen, "\\Seen"),
        (m.answered, "\\Answered"),
        (m.flagged, "\\Flagged"),
        (m.draft, "\\Draft"),
    ] {
        if on {
            f.push(name);
        }
    }
    f.extend(m.keywords.iter().map(String::as_str));
    (!f.is_empty()).then(|| format!("({})", f.join(" ")))
}

/// The user's home folder.
fn home() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
}

impl Service {
    /// This user's Thunderbird profiles (regular, Snap and Flatpak).
    pub fn thunderbird_profiles(&self) -> Vec<ThunderbirdProfile> {
        home().map(|h| rustlook_import::scan::thunderbird_profiles(&h)).unwrap_or_default()
    }

    async fn open_source(&self, kind: SourceKind, path: &Path) -> Result<rustlook_import::Source> {
        let readpst = self.settings().import.readpst;
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || rustlook_import::open(kind, &path, &readpst))
            .await
            .map_err(|e| crate::Error::Action(trf!("import interrupted: {e}", e = e)))?
            .map_err(Into::into)
    }

    /// Which folders would be imported and where (without touching the account).
    pub async fn import_plan(&self, kind: SourceKind, path: &Path) -> Result<Vec<PlannedFolder>> {
        let source = self.open_source(kind, path).await?;
        let root = self.settings().import.root_folder;
        Ok(source
            .folders
            .iter()
            .map(|f| PlannedFolder {
                source: f.path.join("/"),
                target: target_levels(&root, &f.path)
                    .iter()
                    .map(|l| clean_level(l, "/"))
                    .collect::<Vec<_>>()
                    .join("/"),
            })
            .collect())
    }

    /// Imports the mail in `path` into the account and syncs it when finished.
    pub async fn import_mail(
        &self,
        account_id: i64,
        kind: SourceKind,
        path: &Path,
        progress: &(dyn Fn(ImportProgress) + Send + Sync),
    ) -> Result<ImportReport> {
        let account = self.store().account(account_id)?;
        let source = self.open_source(kind, path).await?;
        if source.folders.is_empty() {
            return Err(crate::Error::Action(trf!(
                "there is no mail to import in {}",
                path.display()
            )));
        }
        let cfg = self.settings().import;
        let mut client = self.imap_connect(&account).await?;
        let delimiter = client.delimiter().await?;
        let mut existing: HashSet<String> =
            client.list_folders().await?.into_iter().map(|f| f.path).collect();
        let mut known = if cfg.skip_duplicates {
            self.store().account_message_ids(account_id)?
        } else {
            HashSet::new()
        };

        let mut report = ImportReport::default();
        let mut seen_messages = 0;
        let count = source.folders.len();
        for (i, folder) in source.folders.iter().enumerate() {
            let name = folder.path.join("/");
            progress(ImportProgress {
                folder: name.clone(),
                folder_index: i + 1,
                folder_count: count,
                messages: seen_messages,
            });
            let target = self
                .ensure_folder(&mut client, &delimiter, &mut existing, &cfg.root_folder, folder)
                .await;
            let mut any = false;
            let mut consecutive_failures = 0;
            let messages = rustlook_import::messages(folder)?;
            for m in messages {
                seen_messages += 1;
                if seen_messages % 50 == 0 {
                    progress(ImportProgress {
                        folder: name.clone(),
                        folder_index: i + 1,
                        folder_count: count,
                        messages: seen_messages,
                    });
                }
                let m = match m {
                    Ok(m) => m,
                    Err(e) => {
                        tracing::warn!(carpeta = %name, error = %e, "could not read a message");
                        report.failed += 1;
                        continue;
                    }
                };
                if m.raw.is_empty() {
                    continue;
                }
                if cfg.skip_deleted && m.deleted {
                    report.deleted += 1;
                    continue;
                }
                if let Some(id) = &m.message_id
                    && cfg.skip_duplicates
                    && !known.insert(id.clone())
                {
                    report.duplicates += 1;
                    continue;
                }
                let flags = if cfg.keep_flags { imap_flags(&m) } else { None };
                match client.append_dated(&target, flags.as_deref(), m.date, &m.raw).await {
                    Ok(()) => {
                        report.imported += 1;
                        any = true;
                        consecutive_failures = 0;
                    }
                    Err(e) => {
                        tracing::warn!(carpeta = %target, error = %e, "the server rejected a message");
                        report.failed += 1;
                        consecutive_failures += 1;
                        if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                            // This folder is abandoned and the rest go on.
                            report.skipped_folders.push(format!("{name}: {e}"));
                            break;
                        }
                    }
                }
            }
            report.folders += usize::from(any);
        }
        progress(ImportProgress {
            folder: String::new(),
            folder_index: count,
            folder_count: count,
            messages: seen_messages,
        });
        if let Err(e) = client.logout().await {
            tracing::debug!(error = %e, "IMAP logout");
        }
        tracing::info!(?report, origen = %path.display(), "import finished");
        // What was uploaded is already safe on the server: a failure here does not undo it.
        if let Err(e) = self.sync_account(account_id).await {
            tracing::warn!(error = %e, "sync after importing");
        }
        Ok(report)
    }

    /// Creates (if needed) the destination folder and its parents. Returns its IMAP path.
    async fn ensure_folder(
        &self,
        client: &mut rustlook_mail::imap::ImapClient,
        delimiter: &str,
        existing: &mut HashSet<String>,
        root: &str,
        folder: &SourceFolder,
    ) -> String {
        let mut path = String::new();
        for level in target_levels(root, &folder.path) {
            let prefix = if path.is_empty() { String::new() } else { format!("{path}{delimiter}") };
            let name = clean_level(&level, delimiter);
            // Maildir++ (Dovecot, Courier) does not allow dots in names ("imap.gmail.com"): if it
            // cannot be created, "_" is tried.
            let mut candidates = vec![name.clone()];
            if name.contains('.') {
                candidates.push(name.replace('.', "_"));
            }
            let full = |c: &str| format!("{prefix}{}", utf7_imap::encode_utf7_imap(c.to_string()));
            let mut chosen = None;
            for c in &candidates {
                let p = full(c);
                let exists =
                    existing.contains(&p) || (prefix.is_empty() && p.eq_ignore_ascii_case("INBOX"));
                if exists {
                    chosen = Some(p);
                    break;
                }
                match client.create_folder(&p).await {
                    Ok(()) => {
                        existing.insert(p.clone());
                        chosen = Some(p);
                        break;
                    }
                    Err(e) => tracing::debug!(carpeta = %p, error = %e, "CREATE"),
                }
            }
            // It may exist without LIST having returned it: APPEND will tell.
            path = chosen.unwrap_or_else(|| full(&name));
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        assert_eq!(target_levels("Imported", &["Inbox".into()]), ["Imported", "Inbox"]);
        assert_eq!(target_levels(" A / B ", &["x".into()]), ["A", "B", "x"]);
        assert_eq!(target_levels("", &[]), ["Imported"]);
        assert_eq!(clean_level("a.b/c", "."), "a_b_c");
        assert_eq!(clean_level("  ", "/"), "_");
    }

    #[test]
    fn flags() {
        let mut m = rustlook_import::MboxMessage::default();
        assert_eq!(imap_flags(&m), None);
        m.seen = true;
        m.flagged = true;
        m.keywords = vec!["$label1".into()];
        assert_eq!(imap_flags(&m).as_deref(), Some("(\\Seen \\Flagged $label1)"));
    }
}
