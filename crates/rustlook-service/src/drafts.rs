// SPDX-License-Identifier: GPL-3.0-or-later
//! Borradores en la carpeta Drafts del servidor.
//!
//! Cada borrador tiene un Message-ID fijo (`draft_id`). Guardar de nuevo añade la
//! versión nueva y borra la anterior, así nunca se pierde contenido.

use crate::{Error, Result, Service};
use rustlook_core::{Account, Address, Folder, FolderRole, OutgoingMessage};
use rustlook_mail::smtp;

impl Service {
    /// Guarda (o actualiza) un borrador y devuelve su `draft_id`.
    pub async fn save_draft(
        &self,
        account_id: i64,
        out: &OutgoingMessage,
        draft_id: Option<&str>,
    ) -> Result<String> {
        let (account, drafts) = self.drafts_folder(account_id)?;
        let from =
            Address { name: Some(account.display_name.clone()), email: account.email.clone() };
        let id = draft_id.map(str::to_string).unwrap_or_else(|| smtp::new_message_id(&from));
        let raw = smtp::build_draft(&from, out, &id)?.formatted();

        let mut client = self.imap_connect(&account).await?;
        client.select(&drafts.path).await?;
        let old = client.find_by_message_id(&id).await?;
        client.append(&drafts.path, Some("(\\Draft \\Seen)"), &raw).await?;
        client.delete_messages(&old).await?;
        let _ = client.logout().await;

        self.forget_local(account_id, &drafts, &id)?;
        Ok(id)
    }

    /// Borra el borrador (tras enviarlo o descartarlo).
    pub async fn discard_draft(&self, account_id: i64, draft_id: &str) -> Result<()> {
        let (account, drafts) = self.drafts_folder(account_id)?;
        let mut client = self.imap_connect(&account).await?;
        client.select(&drafts.path).await?;
        let uids = client.find_by_message_id(draft_id).await?;
        client.delete_messages(&uids).await?;
        let _ = client.logout().await;
        self.forget_local(account_id, &drafts, draft_id)
    }

    /// Reconstruye un borrador guardado para seguir editándolo.
    /// Devuelve el mensaje y su `draft_id` (si tiene Message-ID).
    pub fn open_draft(&self, message_id: i64) -> Result<(OutgoingMessage, Option<String>)> {
        let store = self.store();
        let m = store.message(message_id)?;
        let body = store.message_body(message_id)?.and_then(|b| b.text).unwrap_or_default();
        let mut attachments = Vec::new();
        for a in store.attachments(message_id)?.into_iter().filter(|a| a.content_id.is_none()) {
            let (meta, data) = store.attachment_data(a.id)?;
            attachments.push(rustlook_core::AttachmentData {
                filename: meta.filename,
                content_type: meta.content_type,
                content_id: None,
                data,
            });
        }
        let out = OutgoingMessage {
            to: m.to,
            cc: m.cc,
            subject: m.subject,
            body_text: body,
            attachments,
            ..Default::default()
        };
        Ok((out, m.message_id))
    }

    fn drafts_folder(&self, account_id: i64) -> Result<(Account, Folder)> {
        let store = self.store();
        let account = store.account(account_id)?;
        let drafts = store
            .folders(account_id)?
            .into_iter()
            .find(|f| f.role == Some(FolderRole::Drafts))
            .ok_or_else(|| {
                Error::Invalid(rustlook_core::Error::Invalid(
                    "la cuenta no tiene carpeta de borradores (sincroniza primero)".into(),
                ))
            })?;
        Ok((account, drafts))
    }

    /// Quita de la copia local las versiones viejas; la nueva llega al sincronizar.
    fn forget_local(&self, account_id: i64, drafts: &Folder, draft_id: &str) -> Result<()> {
        let store = self.store();
        for (id, _) in store.find_by_message_id(account_id, draft_id)? {
            if store.message(id)?.folder_id == drafts.id {
                store.delete_message(id)?;
            }
        }
        Ok(())
    }
}
