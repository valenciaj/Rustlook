// SPDX-License-Identifier: GPL-3.0-or-later
//! Importar correo de Thunderbird (mbox, perfiles), Maildir y Outlook (PST).
//!
//! Los mensajes se suben con IMAP APPEND a una cuenta, bajo la carpeta
//! `[import] root_folder` y con el mismo árbol que en el origen. Así quedan en
//! el servidor (y en los demás equipos) y la sincronización normal los baja.

use crate::{Result, Service};
use rustlook_import::SourceFolder;
pub use rustlook_import::{SourceKind, ThunderbirdProfile};
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Fallos seguidos al subir tras los que se deja la carpeta (no se puede crear,
/// cuota llena...).
const MAX_CONSECUTIVE_FAILURES: usize = 10;

/// Resultado de una importación.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    /// Carpetas de origen con algún mensaje.
    pub folders: usize,
    /// Mensajes subidos.
    pub imported: usize,
    /// Saltados porque su Message-ID ya estaba en la cuenta.
    pub duplicates: usize,
    /// Saltados porque estaban borrados en el origen.
    pub deleted: usize,
    /// Ilegibles o que el servidor rechazó.
    pub failed: usize,
    /// Carpetas que se dejaron a medias porque el servidor no aceptaba sus
    /// mensajes, con el motivo.
    pub skipped_folders: Vec<String>,
}

/// Por dónde va la importación.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportProgress {
    /// Carpeta de origen (niveles separados por `/`).
    pub folder: String,
    /// Número de carpeta (desde 1) y total.
    pub folder_index: usize,
    pub folder_count: usize,
    /// Mensajes ya mirados en total.
    pub messages: usize,
}

/// Carpeta de origen con su destino en la cuenta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedFolder {
    /// En el origen, niveles separados por `/`.
    pub source: String,
    /// En la cuenta, niveles separados por `/`.
    pub target: String,
}

/// Niveles de la carpeta de destino.
fn target_levels(root: &str, source: &[String]) -> Vec<String> {
    let mut levels: Vec<String> =
        root.split('/').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    levels.extend(source.iter().cloned());
    if levels.is_empty() {
        levels.push("Importado".into());
    }
    levels
}

/// Quita del nombre los separadores de niveles del servidor.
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

/// Carpeta personal del usuario.
fn home() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
}

impl Service {
    /// Perfiles de Thunderbird de este usuario (normal, Snap y Flatpak).
    pub fn thunderbird_profiles(&self) -> Vec<ThunderbirdProfile> {
        home().map(|h| rustlook_import::scan::thunderbird_profiles(&h)).unwrap_or_default()
    }

    async fn open_source(&self, kind: SourceKind, path: &Path) -> Result<rustlook_import::Source> {
        let readpst = self.settings().import.readpst;
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || rustlook_import::open(kind, &path, &readpst))
            .await
            .map_err(|e| crate::Error::Action(format!("importación interrumpida: {e}")))?
            .map_err(Into::into)
    }

    /// Qué carpetas se importarían y dónde (sin tocar la cuenta).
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

    /// Importa el correo de `path` en la cuenta y la sincroniza al acabar.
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
            return Err(crate::Error::Action(format!(
                "no hay correo que importar en {}",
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
                        tracing::warn!(carpeta = %name, error = %e, "no se pudo leer un mensaje");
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
                        tracing::warn!(carpeta = %target, error = %e, "el servidor rechazó un mensaje");
                        report.failed += 1;
                        consecutive_failures += 1;
                        if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                            // Se deja esta carpeta y se sigue con las demás.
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
            tracing::debug!(error = %e, "logout IMAP");
        }
        tracing::info!(?report, origen = %path.display(), "importación terminada");
        // Lo subido ya está a salvo en el servidor: un fallo aquí no lo deshace.
        if let Err(e) = self.sync_account(account_id).await {
            tracing::warn!(error = %e, "sincronizar tras importar");
        }
        Ok(report)
    }

    /// Crea (si hace falta) la carpeta de destino y sus padres. Devuelve su ruta IMAP.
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
            // Maildir++ (Dovecot, Courier) no admite puntos en los nombres
            // («imap.gmail.com»): si no se puede crear, se prueba con «_».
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
            // Puede que exista sin que LIST la diera: APPEND dirá.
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
        assert_eq!(target_levels("Importado", &["Inbox".into()]), ["Importado", "Inbox"]);
        assert_eq!(target_levels(" A / B ", &["x".into()]), ["A", "B", "x"]);
        assert_eq!(target_levels("", &[]), ["Importado"]);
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
