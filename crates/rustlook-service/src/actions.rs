// SPDX-License-Identifier: GPL-3.0-or-later
//! Acciones sobre mensajes: mover, archivar y borrar. Primero en el servidor,
//! después en local; así la copia local nunca se adelanta a lo que pasó de verdad.

use crate::{Error, Result, Service};
use rustlook_core::{Folder, FolderRole};

impl Service {
    /// Mueve un mensaje a otra carpeta de la misma cuenta. Llevarlo a Correo no
    /// deseado enseña al filtro que es spam; sacarlo de allí, que no lo es.
    pub async fn move_message(&self, message_id: i64, target_folder: i64) -> Result<()> {
        let learn = {
            let store = self.store();
            let src = store.folder(store.message(message_id)?.folder_id)?.role;
            let dst = store.folder(target_folder)?.role;
            match (src, dst) {
                (Some(FolderRole::Junk), Some(FolderRole::Junk)) => None,
                (_, Some(FolderRole::Junk)) => Some(true),
                (Some(FolderRole::Junk), Some(FolderRole::Trash)) => None,
                (Some(FolderRole::Junk), _) => Some(false),
                _ => None,
            }
        };
        if let Some(is_spam) = learn
            && let Err(e) = self.train_spam(message_id, is_spam)
        {
            tracing::warn!(error = %e, "el filtro de spam no pudo aprender");
        }
        self.move_message_untrained(message_id, target_folder).await
    }

    /// Mueve sin enseñar nada al filtro de spam.
    pub(crate) async fn move_message_untrained(
        &self,
        message_id: i64,
        target_folder: i64,
    ) -> Result<()> {
        let (account, src, target, uid) = {
            let store = self.store();
            let m = store.message(message_id)?;
            let src = store.folder(m.folder_id)?;
            let target = store.folder(target_folder)?;
            if target.account_id != src.account_id {
                return Err(Error::Invalid(rustlook_core::Error::Invalid(
                    "la carpeta de destino es de otra cuenta".into(),
                )));
            }
            (store.account(src.account_id)?, src, target, m.uid)
        };
        if src.id == target.id {
            return Ok(());
        }
        let mut client = self.imap_connect(&account).await?;
        client.select(&src.path).await?;
        client.move_messages(&[uid], &target.path).await?;
        let _ = client.logout().await;
        // La copia en el destino llegará con la próxima sincronización (UID nuevo).
        self.store().delete_message(message_id)?;
        Ok(())
    }

    /// Archiva: mueve a la carpeta con rol "archive".
    pub async fn archive_message(&self, message_id: i64) -> Result<()> {
        let archive = self.folder_with_role(message_id, FolderRole::Archive)?.ok_or_else(|| {
            Error::Invalid(rustlook_core::Error::Invalid(
                "la cuenta no tiene carpeta de archivo".into(),
            ))
        })?;
        self.move_message(message_id, archive.id).await
    }

    /// Borra: a la Papelera, o definitivamente si ya está en ella (o no hay Papelera).
    pub async fn delete_message(&self, message_id: i64) -> Result<()> {
        let trash = self.folder_with_role(message_id, FolderRole::Trash)?;
        let (account, src, uid) = {
            let store = self.store();
            let m = store.message(message_id)?;
            let src = store.folder(m.folder_id)?;
            (store.account(src.account_id)?, src, m.uid)
        };
        match trash {
            Some(t) if t.id != src.id => self.move_message(message_id, t.id).await,
            _ => {
                let mut client = self.imap_connect(&account).await?;
                client.select(&src.path).await?;
                client.delete_messages(&[uid]).await?;
                let _ = client.logout().await;
                self.store().delete_message(message_id)?;
                Ok(())
            }
        }
    }

    fn folder_with_role(&self, message_id: i64, role: FolderRole) -> Result<Option<Folder>> {
        let store = self.store();
        let m = store.message(message_id)?;
        let account_id = store.folder(m.folder_id)?.account_id;
        Ok(store.folders(account_id)?.into_iter().find(|f| f.role == Some(role)))
    }
}
