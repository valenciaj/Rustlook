// SPDX-License-Identifier: GPL-3.0-or-later
//! Actions on messages: move, archive and delete. First on the server, then locally; that way
//! the local copy never gets ahead of what really happened.

use crate::{Error, Result, Service};
use rustlook_core::{Folder, FolderRole};
use rustlook_i18n::tr;

impl Service {
    /// Moves a message to another folder of the same account. Taking it to Junk teaches the
    /// filter that it is spam; taking it out, that it is not.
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
            tracing::warn!(error = %e, "the spam filter could not learn");
        }
        self.move_message_untrained(message_id, target_folder).await
    }

    /// Moves without teaching the spam filter anything.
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
                    tr("the destination folder belongs to another account").into(),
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
        // The copy in the destination will arrive with the next sync (new UID).
        self.store().delete_message(message_id)?;
        Ok(())
    }

    /// Deletes: to the Trash, or permanently if it is already there (or there is no Trash).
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
