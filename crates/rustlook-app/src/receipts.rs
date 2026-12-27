// SPDX-License-Identifier: GPL-3.0-or-later
//! Read receipts: the strip in the reader, where the user decides whether to send one and sees
//! the ones received, and their settings.

use crate::icons::RowIcon;
use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::config::{Config, ReceiptPolicy};
use rustlook_core::{Address, ReceiptAnswer, ReceiptKind, ReceiptRequest, Receipts};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::sync::Arc;

/// Place for the strip. It stays hidden unless there is something to say.
pub fn slot(service: &Arc<Service>, message_id: i64, toasts: &adw::ToastOverlay) -> gtk::Widget {
    let slot = adw::Bin::builder().visible(false).build();
    let (svc, weak, toasts) = (service.clone(), slot.downgrade(), toasts.clone());
    glib::spawn_future_local(async move {
        let s = svc.clone();
        match run_bg(async move { s.receipts(message_id) }).await {
            // The strip is gone if another message was opened in the meantime.
            Ok(r) => {
                if let Some(slot) = weak.upgrade() {
                    show(&svc, message_id, &slot, &r, &toasts);
                }
            }
            Err(e) => tracing::warn!(error = %e, "could not read the read receipts"),
        }
    });
    slot.upcast()
}

fn who(a: &Address) -> &str {
    a.name.as_deref().unwrap_or(&a.email)
}

fn line(icon: &str, text: &str) -> gtk::Box {
    let row = gtk::Box::builder().spacing(8).margin_start(10).margin_end(4).build();
    row.append(&gtk::Image::from_icon_name(icon));
    row.append(
        &gtk::Label::builder()
            .label(text)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .hexpand(true)
            .margin_top(8)
            .margin_bottom(8)
            .build(),
    );
    row
}

fn show(
    service: &Arc<Service>,
    message_id: i64,
    slot: &adw::Bin,
    r: &Receipts,
    toasts: &adw::ToastOverlay,
) {
    let card =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["card"]).build();
    for receipt in &r.received {
        let at = receipt.at.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M");
        let name = who(&receipt.from);
        let (icon, text) = match receipt.kind {
            ReceiptKind::Displayed => {
                ("mail-read-symbolic", trf!("Read by {name} on {at}", name = name, at = at))
            }
            ReceiptKind::Deleted => (
                "user-trash-symbolic",
                trf!("Deleted by {name} on {at}, perhaps without reading it", name = name, at = at),
            ),
        };
        let row = line(icon, &text);
        row.set_tooltip_text(Some(&receipt.from.email));
        card.append(&row);
    }
    if r.requested && r.received.is_empty() {
        card.append(&line(
            "mail-unread-symbolic",
            tr("You asked for a read receipt. None has arrived yet."),
        ));
    }
    match &r.request {
        Some(q) if q.answer == Some(ReceiptAnswer::Sent) => {
            card.append(&line("mail-read-symbolic", tr("You sent the read receipt.")));
        }
        Some(q) if q.answer.is_none() => {
            card.append(&question(service, message_id, slot, q, toasts));
        }
        _ => {}
    }
    slot.set_visible(card.first_child().is_some());
    slot.set_child(Some(&card));
}

fn question(
    service: &Arc<Service>,
    message_id: i64,
    slot: &adw::Bin,
    request: &ReceiptRequest,
    toasts: &adw::ToastOverlay,
) -> gtk::Box {
    let mut text = tr("The sender asks for confirmation that you have read this message.").into();
    if request.elsewhere {
        let to: Vec<_> = request.to.iter().map(|a| a.email.as_str()).collect();
        let warning = trf!("It would go to another address: {}.", to.join(", "));
        text = format!("{text} {warning}");
    }
    let row = line("mail-read-symbolic", &text);
    let buttons = gtk::Box::builder().spacing(4).valign(gtk::Align::Center).build();
    for (label, send) in [(tr("Do not send"), false), (tr("Send receipt"), true)] {
        let button = gtk::Button::builder()
            .label(label)
            .css_classes(["flat"])
            .margin_top(4)
            .margin_bottom(4)
            .build();
        let (svc, slot, toasts, buttons2) =
            (service.clone(), slot.downgrade(), toasts.clone(), buttons.downgrade());
        button.connect_clicked(move |_| {
            // One decision at a time.
            if let Some(b) = buttons2.upgrade() {
                b.set_sensitive(false);
            }
            let (svc, slot, toasts, buttons) =
                (svc.clone(), slot.clone(), toasts.clone(), buttons2.clone());
            // Quitting waits for it.
            let hold = crate::background::hold();
            glib::spawn_future_local(async move {
                let _hold = hold;
                let s = svc.clone();
                let done = run_bg(async move { s.answer_receipt(message_id, send).await }).await;
                match done {
                    Ok(r) => {
                        if let Some(slot) = slot.upgrade() {
                            show(&svc, message_id, &slot, &r, &toasts);
                        }
                    }
                    Err(e) => {
                        if let Some(b) = buttons.upgrade() {
                            b.set_sensitive(true);
                        }
                        let toast = adw::Toast::builder()
                            .title(trf!("Could not send the read receipt: {e}", e = e))
                            .use_markup(false)
                            .timeout(8)
                            .build();
                        toasts.add_toast(toast);
                    }
                }
            });
        });
        buttons.append(&button);
    }
    row.append(&buttons);
    row
}

/// Its group in Preferences → General.
pub struct ReceiptPrefs {
    pub group: adw::PreferencesGroup,
    request: adw::SwitchRow,
    answer: adw::ComboRow,
}

/// In the order of the list.
const POLICIES: [ReceiptPolicy; 2] = [ReceiptPolicy::Ask, ReceiptPolicy::Never];

impl ReceiptPrefs {
    pub fn new(c: &Config) -> Self {
        let request = adw::SwitchRow::builder()
            .title(tr("Ask for one in new messages"))
            .subtitle(tr("It can be changed in each message, with the clock button"))
            .active(c.receipts.request)
            .build()
            .with_icon("mail-send-symbolic");
        let names = [tr("Ask me each time"), tr("Never send them")];
        let selected = POLICIES.iter().position(|p| *p == c.receipts.answer).unwrap_or(0);
        let answer = adw::ComboRow::builder()
            .title(tr("When someone asks me for one"))
            .model(&gtk::StringList::new(&names))
            .selected(selected as u32)
            .build()
            .with_icon("mail-read-symbolic");
        let group = adw::PreferencesGroup::builder()
            .title(tr("Read receipts"))
            .description(tr("They tell the sender that a message has been read. Rustlook never \
                sends one without asking you."))
            .build();
        group.add(&request);
        group.add(&answer);
        Self { group, request, answer }
    }

    pub fn apply(&self, c: &mut Config) {
        c.receipts.request = self.request.is_active();
        c.receipts.answer =
            POLICIES.get(self.answer.selected() as usize).copied().unwrap_or_default();
    }
}
