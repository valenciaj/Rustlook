// SPDX-License-Identifier: GPL-3.0-or-later
//! Sincronización IMAP incremental de una cuenta.
//!
//! Por carpeta: si cambia UIDVALIDITY se descarta la copia local; se borran
//! los mensajes que ya no están en el servidor, se actualizan las flags y se
//! descargan los UID nuevos en lotes.

use crate::{Result, Service};
use rustlook_core::FolderRole;
use rustlook_mail::imap::ImapClient;
use rustlook_store::FolderSync;
use std::collections::{BTreeSet, HashMap, HashSet};

/// Mensajes por petición FETCH.
const BATCH: usize = 50;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub folders: usize,
    pub new_messages: usize,
    pub updated_flags: usize,
    pub deleted: usize,
    /// Acciones de reglas aplicadas al correo nuevo.
    pub rules_applied: usize,
    /// Mensajes nuevos apartados a Correo no deseado.
    pub spam: usize,
    /// Respuestas automáticas enviadas.
    pub auto_replies: usize,
    /// Mensajes antiguos llevados al archivo (archivado automático).
    pub archived: usize,
}

impl Service {
    /// Conecta con el servidor IMAP de la cuenta y la sincroniza.
    pub async fn sync_account(&self, account_id: i64) -> Result<SyncReport> {
        let account = self.store().account(account_id)?;
        let client = self.imap_connect(&account).await?;
        self.sync_with(account_id, client).await
    }

    /// Sincroniza usando un cliente ya conectado (útil para tests con TLS propio).
    pub async fn sync_with(&self, account_id: i64, mut client: ImapClient) -> Result<SyncReport> {
        let mut report = SyncReport::default();
        let labels_on_server = self.settings().labels.sync_to_server;
        let remote = client.list_folders().await?;

        let mut keep = Vec::new();
        let mut selectable = Vec::new();
        for f in &remote {
            let id = self.store().upsert_folder(account_id, &f.path, &f.name, f.role)?;
            keep.push(id);
            if f.selectable {
                selectable.push((id, f.path.clone()));
            }
        }
        self.store().delete_folders_except(account_id, &keep)?;
        report.folders = selectable.len();

        let inbox =
            remote.iter().find(|f| f.role == Some(FolderRole::Inbox)).map(|f| f.path.clone());
        for (folder_id, path) in selectable {
            let status = client.select(&path).await?;
            let saved = self.store().folder_sync_state(folder_id)?;
            // Las reglas solo tocan correo nuevo, no lo que ya había en la primera sincronización.
            let apply_rules =
                inbox.as_deref() == Some(path.as_str()) && saved.uidvalidity.is_some();
            let mut arrived = Vec::new();
            if saved.uidvalidity.is_some_and(|v| v != status.uidvalidity) {
                tracing::info!(path, "UIDVALIDITY cambió: se descarta la copia local");
                self.store().clear_folder(folder_id)?;
            }

            let mut remote_flags: HashMap<u32, _> = HashMap::new();
            let mut remote_keywords: HashMap<u32, BTreeSet<String>> = HashMap::new();
            for (uid, flags, keywords) in client.uids_flags_keywords(&status).await? {
                remote_flags.insert(uid, flags);
                remote_keywords.insert(uid, keywords.iter().map(|k| k.to_lowercase()).collect());
            }
            let local = self.store().local_uids(folder_id)?;
            let mut local_uids = HashSet::new();
            {
                let store = self.store();
                let mut local_keywords = store.folder_keywords(folder_id)?;
                for (id, uid, flags) in local {
                    match remote_flags.get(&uid) {
                        None => {
                            store.delete_message(id)?;
                            report.deleted += 1;
                        }
                        Some(f) => {
                            if *f != flags {
                                store.set_flags(id, *f)?;
                                report.updated_flags += 1;
                            }
                            let here = local_keywords.remove(&id).unwrap_or_default();
                            let there = remote_keywords.remove(&uid).unwrap_or_default();
                            // Etiquetas solo locales: lo del servidor se suma, nada se quita.
                            let merged: BTreeSet<String> = if labels_on_server {
                                there
                            } else {
                                here.union(&there).cloned().collect()
                            };
                            if merged != here {
                                let merged: Vec<String> = merged.into_iter().collect();
                                store.set_keywords(id, &merged)?;
                                report.updated_flags += 1;
                            }
                            local_uids.insert(uid);
                        }
                    }
                }
            }

            let mut new: Vec<u32> =
                remote_flags.keys().copied().filter(|u| !local_uids.contains(u)).collect();
            // Los más recientes primero, para que aparezcan antes en la bandeja.
            new.sort_unstable_by(|a, b| b.cmp(a));
            for chunk in new.chunks(BATCH) {
                let messages = client.fetch_messages(chunk).await?;
                let mut store = self.store();
                for m in &messages {
                    let id = store.upsert_message(folder_id, m)?;
                    if apply_rules {
                        arrived.push((id, m.clone()));
                    }
                }
                report.new_messages += messages.len();
            }
            if !arrived.is_empty() {
                // Primero el spam: así ni las reglas ni la respuesta automática lo tocan.
                let spam = self.filter_spam(account_id, &mut client, &arrived).await?;
                report.spam += spam.len();
                arrived.retain(|(id, _)| !spam.contains(id));
            }
            if !arrived.is_empty() {
                let (applied, removed) =
                    self.apply_rules(account_id, &mut client, &arrived).await?;
                report.rules_applied += applied;
                // No se contesta a lo que una regla ha apartado (p. ej. a la Papelera).
                arrived.retain(|(id, _)| !removed.contains(id));
                report.auto_replies += self.auto_reply(account_id, &arrived).await?;
            }

            self.store().set_folder_sync_state(
                folder_id,
                FolderSync { uidvalidity: Some(status.uidvalidity), uidnext: status.uidnext },
            )?;
        }

        report.archived = self.auto_archive_after_sync(account_id, &mut client).await;

        if let Err(e) = client.logout().await {
            tracing::debug!(error = %e, "logout IMAP");
        }
        Ok(report)
    }
}

impl Service {
    /// Aplica las reglas activas a los mensajes recién llegados a la bandeja de
    /// entrada (ya seleccionada en `client`). Devuelve cuántas acciones hizo y
    /// qué mensajes salieron de la bandeja.
    async fn apply_rules(
        &self,
        account_id: i64,
        client: &mut ImapClient,
        arrived: &[(i64, rustlook_core::NewMessage)],
    ) -> Result<(usize, Vec<i64>)> {
        use rustlook_core::RuleAction;
        let (rules, trash) = {
            let store = self.store();
            let rules: Vec<_> = store
                .rules()?
                .into_iter()
                .filter(|r| r.enabled && r.rule.account_id.is_none_or(|a| a == account_id))
                .collect();
            let trash = store
                .folders(account_id)?
                .into_iter()
                .find(|f| f.role == Some(FolderRole::Trash))
                .map(|f| f.path);
            (rules, trash)
        };
        if rules.is_empty() {
            return Ok((0, Vec::new()));
        }
        let (mut done, mut removed) = (0, Vec::new());
        for (id, m) in arrived {
            let mut flags = m.flags;
            for r in rules.iter().filter(|r| r.rule.matches(m)) {
                let target = match r.rule.action {
                    RuleAction::MarkRead => {
                        flags.seen = true;
                        None
                    }
                    RuleAction::Flag => {
                        flags.flagged = true;
                        None
                    }
                    RuleAction::Move => {
                        let f = r.rule.target_folder_id.map(|f| self.store().folder(f));
                        Some(f.transpose()?.map(|f| f.path))
                    }
                    RuleAction::Label => {
                        let Some(label) = r.rule.label_id else { continue };
                        let keyword = self.store().label(label)?.keyword;
                        // En el servidor (si así se configura), para que la etiqueta
                        // viaje con el mensaje si otra regla lo mueve.
                        if self.settings().labels.sync_to_server {
                            client.store_keywords(m.uid, &[keyword.as_str()], &[]).await?;
                        }
                        let store = self.store();
                        let mut kws: Vec<String> =
                            store.message_keywords(*id)?.into_iter().collect();
                        if !kws.iter().any(|k| k.eq_ignore_ascii_case(&keyword)) {
                            kws.push(keyword);
                            store.set_keywords(*id, &kws)?;
                        }
                        None
                    }
                    // Sin Papelera no se borra nada de forma definitiva por una regla.
                    RuleAction::Delete => match &trash {
                        Some(t) => Some(Some(t.clone())),
                        None => {
                            tracing::warn!(regla = %r.rule.name, "sin Papelera: no se borra");
                            continue;
                        }
                    },
                };
                done += 1;
                if let Some(target) = target {
                    if flags != m.flags {
                        client.store_flags(m.uid, flags).await?;
                    }
                    let Some(path) = target else { continue };
                    client.move_messages(&[m.uid], &path).await?;
                    // Aparecerá en la carpeta destino en la siguiente sincronización.
                    self.store().delete_message(*id)?;
                    removed.push(*id);
                    tracing::info!(regla = %r.rule.name, uid = m.uid, "regla aplicada");
                    flags = m.flags;
                    break;
                }
                tracing::info!(regla = %r.rule.name, uid = m.uid, "regla aplicada");
            }
            if flags != m.flags {
                client.store_flags(m.uid, flags).await?;
                self.store().set_flags(*id, flags)?;
            }
        }
        Ok((done, removed))
    }
}
