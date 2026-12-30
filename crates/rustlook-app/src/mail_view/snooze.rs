// SPDX-License-Identifier: GPL-3.0-or-later
//! Snoozing from the mail view: the open message or the selected ones.

use super::MailView;
use crate::overflow::OverflowBar;
use chrono::{DateTime, Utc};
use rustlook_core::MessageSummary;
use rustlook_i18n::{tr, trf};
use std::rc::Rc;

/// Messages and when each one came back before the change.
type Before = Vec<(i64, Option<DateTime<Utc>>)>;

impl MailView {
    pub(super) fn setup_snooze(self: &Rc<Self>) {
        // Built each time it opens: it depends on the messages and on the time.
        for button in [&self.snooze_menu, self.selection.snooze_menu()] {
            let weak = Rc::downgrade(self);
            button.set_create_popup_func(move |b| {
                let Some(v) = weak.upgrade() else { return };
                let messages = v.snooze_targets();
                let current = messages.iter().filter_map(|m| m.snoozed_until).min();
                let weak = Rc::downgrade(&v);
                let popover = crate::snooze::popover(&v.service, current, move |until| {
                    if let Some(v) = weak.upgrade() {
                        v.snooze(&messages, until);
                    }
                });
                b.set_popover(Some(&popover));
            });
        }
    }

    /// Opens the menu, with the keyboard. `false` if there is nothing to snooze.
    pub(super) fn open_snooze_menu(&self) -> bool {
        if self.snooze_targets().is_empty() {
            return false;
        }
        if self.selection.active() {
            OverflowBar::popup(self.selection.snooze_menu());
        } else {
            OverflowBar::popup(&self.snooze_menu);
        }
        true
    }

    fn snooze_targets(&self) -> Vec<MessageSummary> {
        if self.selection.active() {
            return self.selected_messages();
        }
        let open = self.current_message.borrow().as_ref().map(|(m, _)| m.id);
        let message = open.and_then(|id| self.service.store().message(id).ok());
        message.into_iter().collect()
    }

    fn snooze(self: &Rc<Self>, messages: &[MessageSummary], until: Option<DateTime<Utc>>) {
        let ids: Vec<i64> = messages.iter().map(|m| m.id).collect();
        let toast = |text: &str| adw::Toast::builder().title(text).timeout(8).build();
        let report = match self.service.snooze_messages(&ids, until) {
            Ok(r) => r,
            Err(e) => return self.toasts.add_toast(toast(&e.to_string())),
        };
        if let Some(old) = self.snooze_toast.take() {
            old.dismiss();
        }
        let next = self.messages_after(&ids);
        self.snooze_changed(&ids);
        if let Some(text) = report.failure() {
            return self.toasts.add_toast(toast(&text));
        }
        self.unselect();
        self.open_listed(&next);
        let text = match (until, report.done) {
            (Some(t), 1) => trf!("Snoozed: back {}", crate::send_later::when(t)),
            (Some(t), n) => {
                trf!("{n} messages snoozed: back {}", n = n, crate::send_later::when(t))
            }
            (None, 1) => tr("The message is back").into(),
            (None, n) => trf!("{n} messages are back", n = n),
        };
        let done = toast(&text);
        done.set_button_label(Some(tr("Undo")));
        let before: Before = messages.iter().map(|m| (m.id, m.snoozed_until)).collect();
        let weak = Rc::downgrade(self);
        done.connect_button_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.undo_snooze(&before);
            }
        });
        self.snooze_toast.replace(Some(done.clone()));
        self.toasts.add_toast(done);
    }

    fn undo_snooze(&self, before: &Before) {
        for (id, until) in before {
            if let Err(e) = self.service.snooze_messages(&[*id], *until) {
                self.toasts.add_toast(adw::Toast::new(&e.to_string()));
            }
        }
        self.snooze_changed(&[]);
    }

    /// Updates the lists; closes the open message if it is one of `ids`.
    fn snooze_changed(&self, ids: &[i64]) {
        let open = self.current_message.borrow().as_ref().map(|(m, _)| m.id);
        if open.is_some_and(|id| ids.contains(&id)) {
            self.clear_reader();
        }
        self.load_folders();
    }
}
