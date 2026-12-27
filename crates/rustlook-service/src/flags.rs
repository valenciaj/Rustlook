// SPDX-License-Identifier: GPL-3.0-or-later
//! Message flags (read, starred...). They change here right away; what the server could not be
//! told is sent on the next sync, touching only the flags that were changed.

use crate::{Result, Service};
use rustlook_core::Flags;
use rustlook_mail::imap::ImapClient;

impl Service {
    /// Changes the flags of a message here and on the server. Without a connection, the change
    /// waits for the next sync.
    pub async fn set_message_flags(&self, message_id: i64, flags: Flags) -> Result<()> {
        {
            let store = self.store();
            if store.message(message_id)?.flags == flags {
                return Ok(());
            }
            store.change_flags(message_id, flags, false)?;
        }
        if let Err(e) = self.send_message_flags(message_id).await {
            tracing::warn!(error = %e, message_id, "flags not sent: they go with the next sync");
        }
        Ok(())
    }

    async fn send_message_flags(&self, message_id: i64) -> Result<()> {
        let (account, path, pending) = {
            let store = self.store();
            let Some(p) = store.pending_flags(message_id)? else { return Ok(()) };
            let f = store.folder(store.message(message_id)?.folder_id)?;
            (store.account(f.account_id)?, f.path, p)
        };
        let mut client = self.imap_connect(&account).await?;
        client.select(&path).await?;
        client.change_flags(pending.uid, pending.before, pending.now).await?;
        let _ = client.logout().await;
        self.store().flags_sent(&pending)?;
        Ok(())
    }

    /// Sends what is pending of a folder, already selected in `client`. It goes before asking for
    /// the server's flags, so that they come with these changes.
    pub(crate) async fn push_pending_flags(
        &self,
        client: &mut ImapClient,
        folder_id: i64,
    ) -> Result<()> {
        let pending = self.store().folder_pending_flags(folder_id)?;
        for p in pending {
            client.change_flags(p.uid, p.before, p.now).await?;
            self.store().flags_sent(&p)?;
        }
        self.store().forget_sent_flags(folder_id)?;
        Ok(())
    }
}
