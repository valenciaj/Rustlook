// SPDX-License-Identifier: GPL-3.0-or-later
//! What the user should know before merging contacts.

use crate::{Result, Service};
use rustlook_core::Merged;
use serde::Serialize;

/// Addresses that Microsoft 365 keeps in a contact.
const GRAPH_EMAILS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergePreview {
    #[serde(flatten)]
    pub merged: Merged,
    /// Names of the synced address books from which contacts will be deleted.
    pub deleted_from: Vec<String>,
    /// The result is in Microsoft 365 and has more addresses than fit there.
    pub too_many_emails: bool,
}

impl Service {
    /// What merging these contacts into the first one would do. It changes nothing.
    pub fn preview_merge(&self, ids: &[i64]) -> Result<MergePreview> {
        let store = self.store();
        let merged = store.preview_merge(ids)?;
        let books = store.address_books()?;
        let mut deleted_from = Vec::new();
        for id in ids.iter().skip(1).filter(|id| **id != ids[0]) {
            let book = store.contact(*id)?.contact.address_book_id;
            if let Some(b) = books.iter().find(|b| b.id == book && b.dav_account_id.is_some())
                && !deleted_from.contains(&b.name)
            {
                deleted_from.push(b.name.clone());
            }
        }
        let graph = books.iter().any(|b| {
            b.id == merged.contact.address_book_id
                && b.dav_account_id.is_some()
                && b.remote_id.as_deref() == Some(crate::graph::CONTACTS)
        });
        let too_many_emails = graph && merged.contact.emails.len() > GRAPH_EMAILS;
        Ok(MergePreview { merged, deleted_from, too_many_emails })
    }
}
