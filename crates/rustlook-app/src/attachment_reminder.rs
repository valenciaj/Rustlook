// SPDX-License-Identifier: GPL-3.0-or-later
//! Warns before sending a message that mentions an attachment and has none.

use crate::icons::RowIcon;
use adw::prelude::*;
use rustlook_core::attachment_reminder::mention;
use rustlook_core::{OutgoingMessage, config::ComposeConfig};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::cell::Cell;
use std::rc::Rc;

/// The composer's check. Once the user chooses to send anyway, it does not ask again.
#[derive(Clone, Default)]
pub struct Reminder {
    confirmed: Rc<Cell<bool>>,
}

impl Reminder {
    /// Whether `out` can be sent now. If not, asks the user, who can go back, attach files
    /// (presses `attach`) or send it anyway (presses `send` again).
    pub fn check(
        &self,
        service: &Service,
        out: &OutgoingMessage,
        send: &gtk::Button,
        attach: &gtk::Button,
    ) -> bool {
        if self.confirmed.get() {
            return true;
        }
        let Some(word) = forgotten(service, out) else { return true };
        let alert = adw::AlertDialog::new(
            Some(tr("Did you forget the attachment?")),
            Some(&trf!("You wrote “{word}”, but the message has no files.", word = word)),
        );
        alert.add_responses(&[
            ("cancel", tr("Go back")),
            ("send", tr("Send anyway")),
            ("attach", tr("Attach files")),
        ]);
        alert.set_response_appearance("attach", adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some("attach"));
        alert.set_close_response("cancel");
        let (confirmed, send2, attach) = (self.confirmed.clone(), send.clone(), attach.clone());
        alert.connect_response(None, move |_, r| match r {
            "send" => {
                confirmed.set(true);
                crate::shortcuts::press(&send2);
            }
            "attach" => {
                crate::shortcuts::press(&attach);
            }
            _ => {}
        });
        alert.present(Some(send));
        false
    }
}

/// The word that mentions the attachment, if there are neither files nor links to files.
fn forgotten(service: &Service, out: &OutgoingMessage) -> Option<String> {
    let c = service.settings().compose;
    // Images embedded in the text are not what is missing.
    if !c.attachment_reminder || out.attachments.iter().any(|a| a.content_id.is_none()) {
        return None;
    }
    let word = mention(&out.subject, &out.body_text, &c.attachment_words)?;
    // Files sent as links (S3 storage) count as attached.
    let shared = service.store().shared_files().unwrap_or_default();
    (!shared.iter().any(|f| out.body_text.contains(&f.url))).then_some(word)
}

/// Its group in Preferences → General.
pub struct ReminderPrefs {
    pub group: adw::PreferencesGroup,
    enabled: adw::SwitchRow,
    words: adw::EntryRow,
}

impl ReminderPrefs {
    pub fn new(c: &ComposeConfig) -> Self {
        let enabled = adw::SwitchRow::builder()
            .title(tr("Warn if the attachment is missing"))
            .subtitle(tr("When sending a message that mentions one and has no files"))
            .active(c.attachment_reminder)
            .build()
            .with_icon("mail-attachment-symbolic");
        let words = adw::EntryRow::builder()
            .title(tr("Words that mention an attachment"))
            .text(&c.attachment_words)
            .sensitive(c.attachment_reminder)
            .build()
            .with_icon("edit-find-symbolic");
        let group = adw::PreferencesGroup::builder()
            .title(tr("Forgotten attachments"))
            .description(tr("Separate the words with commas. An asterisk at the end stands for \
                any ending. Leave them empty to restore the original ones."))
            .build();
        group.add(&enabled);
        group.add(&words);
        let dep = words.clone();
        enabled.connect_active_notify(move |s| dep.set_sensitive(s.is_active()));
        Self { group, enabled, words }
    }

    pub fn apply(&self, c: &mut ComposeConfig) {
        c.attachment_reminder = self.enabled.is_active();
        c.attachment_words = self.words.text().to_string();
    }
}
