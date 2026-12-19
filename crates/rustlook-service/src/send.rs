// SPDX-License-Identifier: GPL-3.0-or-later
//! Envío de correo y copia en Enviados.

use crate::{Result, Service};
use rustlook_core::{Address, FolderRole, OutgoingMessage};
use rustlook_mail::smtp;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendReport {
    pub message_id: Option<String>,
    /// `false` si no hay carpeta de Enviados o falló la copia (el envío sí se hizo).
    pub saved_to_sent: bool,
}

impl Service {
    /// Envía un mensaje desde la cuenta y guarda una copia en su carpeta de Enviados.
    pub async fn send_message(&self, account_id: i64, out: &OutgoingMessage) -> Result<SendReport> {
        out.validate()?;
        let account = self.store().account(account_id)?;
        let from =
            Address { name: Some(account.display_name.clone()), email: account.email.clone() };
        let message = if out.security.is_plain() {
            smtp::build(&from, out)?
        } else {
            self.build_secure(&account, &from, out).await?
        };
        let raw = message.formatted();
        let credential = self.account_credential(&account).await?;
        let tls = if self.insecure_tls {
            Some(smtp::insecure_tls_for_tests(&account.smtp.host)?)
        } else {
            None
        };
        smtp::send(&account.smtp, &credential, &message, tls).await?;
        let message_id = message.headers().get_raw("Message-ID").map(str::to_string);

        // Marcar como respondido el original, si lo tenemos.
        if let Some(orig) = &out.in_reply_to {
            let found = self.store().find_by_message_id(account_id, orig)?;
            for (id, flags) in found {
                let flags = rustlook_core::Flags { answered: true, ..flags };
                if let Err(e) = self.set_message_flags(id, flags).await {
                    tracing::warn!(error = %e, "no se pudo marcar como respondido");
                }
            }
        }

        let sent = self
            .store()
            .folders(account_id)?
            .into_iter()
            .find(|f| f.role == Some(FolderRole::Sent));
        let saved_to_sent = match sent {
            None => false,
            Some(folder) => match self.append_raw(&account, &folder.path, &raw).await {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!(error = %e, "enviado, pero no se pudo guardar en Enviados");
                    false
                }
            },
        };
        Ok(SendReport { message_id, saved_to_sent })
    }

    async fn append_raw(
        &self,
        account: &rustlook_core::Account,
        path: &str,
        raw: &[u8],
    ) -> Result<()> {
        let mut client = self.imap_connect(account).await?;
        client.append(path, Some("(\\Seen)"), raw).await?;
        let _ = client.logout().await;
        Ok(())
    }
}
