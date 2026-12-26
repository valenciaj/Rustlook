// SPDX-License-Identifier: GPL-3.0-or-later
//! Snoozing messages: they leave their folder and come back at the chosen time.
//!
//! It only happens in Rustlook: on the server the message does not move, so other programs still
//! show it. Messages come back while Rustlook is open: the interface calls
//! [`Service::wake_snoozed`] every so often.

use crate::bulk::BulkReport;
use crate::{Result, Service};
use chrono::{DateTime, Duration, Utc};
use rustlook_core::{FolderRole, MessageSummary};
use rustlook_i18n::tr;

/// Longest snooze, in days.
const MAX_DAYS: i64 = 3650;

impl Service {
    /// Hides the messages until `until`; `None` shows them again now. A time that makes no sense
    /// is an error; a message that cannot be snoozed only counts as failed.
    pub fn snooze_messages(&self, ids: &[i64], until: Option<DateTime<Utc>>) -> Result<BulkReport> {
        let now = Utc::now();
        let invalid = |m: &str| Err(rustlook_core::Error::Invalid(m.into()).into());
        match until {
            Some(t) if t <= now => return invalid(tr("choose a time in the future")),
            Some(t) if t > now + Duration::days(MAX_DAYS) => {
                return invalid(tr("a message can be snoozed for 10 years at most"));
            }
            _ => {}
        }
        let mut report = BulkReport::default();
        let store = self.store();
        for &id in ids {
            let m = match store.message(id) {
                Ok(m) => m,
                Err(rustlook_store::Error::NotFound) => {
                    report.fail(1, tr("the message is no longer there").into());
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let role = store.folder(m.folder_id)?.role;
            if until.is_some()
                && matches!(role, Some(FolderRole::Drafts | FolderRole::Trash | FolderRole::Junk))
            {
                report.fail(1, tr("messages in Drafts, Trash and Junk cannot be snoozed").into());
                continue;
            }
            store.set_snoozed(id, until)?;
            report.done += 1;
        }
        Ok(report)
    }

    /// Brings back the messages whose time has come and returns them.
    pub fn wake_snoozed(&self) -> Result<Vec<MessageSummary>> {
        Ok(self.store().wake_snoozed(Utc::now())?)
    }
}
