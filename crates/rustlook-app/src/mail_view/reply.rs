// SPDX-License-Identifier: GPL-3.0-or-later
//! Reply, reply to all and forward the open message.

use super::MailView;
use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_i18n::{tr, trf};
use std::rc::Rc;

impl MailView {
    pub(super) fn setup_reply(self: &Rc<Self>) {
        let [reply, reply_all, forward] = &self.reply_buttons;
        let v = self.clone();
        reply.connect_clicked(move |_| v.clone().reply(false));
        let v = self.clone();
        reply_all.connect_clicked(move |_| v.clone().reply(true));
        let v = self.clone();
        forward.connect_clicked(move |_| v.clone().forward());
    }

    pub(super) fn set_reply_sensitive(&self, sensitive: bool) {
        for b in &self.reply_buttons {
            b.set_sensitive(sensitive);
        }
    }

    fn reply(self: Rc<Self>, all: bool) {
        // The text on screen: if the message was encrypted, it is already decrypted.
        let Some((m, body)) = self.current_message.borrow().clone() else { return };
        let svc = self.service.clone();
        self.set_reply_sensitive(false);
        glib::spawn_future_local(async move {
            let draft = run_bg(async move {
                let formatted = svc.settings().compose.quotes_html();
                svc.prepare_reply(m.id, &body, all, formatted).await.map_err(|e| e.to_string())
            })
            .await;
            self.set_reply_sensitive(self.current_message.borrow().is_some());
            match draft {
                Ok(d) => {
                    if !d.reply_to_checked {
                        self.reply_toast(tr(
                            "Could not check whether the sender wants replies at another address",
                        ));
                    }
                    let account = self.account_of_folder(m.folder_id);
                    self.compose_with_id(d.message, None, account);
                }
                Err(e) => self.reply_toast(&trf!("Could not reply: {e}", e = e)),
            }
        });
    }

    fn forward(self: Rc<Self>) {
        let Some((m, _)) = self.current_message.borrow().clone() else { return };
        let svc = self.service.clone();
        self.set_reply_sensitive(false);
        glib::spawn_future_local(async move {
            // The attachments may have to be downloaded.
            let draft = run_bg(async move {
                let formatted = svc.settings().compose.quotes_html();
                svc.prepare_forward(m.id, formatted).await.map_err(|e| e.to_string())
            })
            .await;
            self.set_reply_sensitive(self.current_message.borrow().is_some());
            match draft {
                Ok(d) => {
                    let account = self.account_of_folder(m.folder_id);
                    self.compose_with_id(d, None, account);
                }
                Err(e) => self.reply_toast(&trf!("Could not forward: {e}", e = e)),
            }
        });
    }

    fn reply_toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::builder().title(text).timeout(6).build());
    }
}
