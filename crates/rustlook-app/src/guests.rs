// SPDX-License-Identifier: GPL-3.0-or-later
//! Guests of an event in its dialog: who is invited, from which account, and what they answered.

use crate::icons::RowIcon;
use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::{Address, Attendance, Event, Guest, Meeting, parse_recipients};
use rustlook_i18n::{tr, trf};
use rustlook_service::Service;
use std::sync::Arc;

/// Group with the guests. Cloning it gives the same widgets.
#[derive(Clone)]
pub struct Guests {
    pub group: adw::PreferencesGroup,
    service: Arc<Service>,
    entry: adw::EntryRow,
    account: adw::ComboRow,
    account_ids: Vec<i64>,
    meeting: Option<Meeting>,
    /// There is an account to send from and the meeting is not someone else's.
    editable: bool,
}

/// `Name <address>`, without the commas that would split it when read back.
fn text(a: &Address) -> String {
    match &a.name {
        Some(n) => format!("{} <{}>", n.replace([',', ';', '<', '>'], " ").trim(), a.email),
        None => a.email.clone(),
    }
}

fn guest_row(g: &Guest) -> adw::ActionRow {
    let (icon, status) = match g.status {
        Attendance::Accepted => ("emblem-ok-symbolic", tr("Will attend")),
        Attendance::Tentative => ("dialog-question-symbolic", tr("May attend")),
        Attendance::Declined => ("window-close-symbolic", tr("Will not attend")),
        Attendance::NeedsAction => ("mail-unread-symbolic", tr("Has not answered yet")),
    };
    adw::ActionRow::builder()
        .title(glib::markup_escape_text(&text(&g.address)))
        .subtitle(status)
        .build()
        .with_icon(icon)
}

impl Guests {
    pub fn new(service: &Arc<Service>, existing: Option<&Event>) -> Self {
        let (accounts, meeting, organizer) = {
            let store = service.store();
            (
                store.accounts().unwrap_or_default(),
                existing.and_then(|e| store.meeting(e.id).ok().flatten()),
                existing.and_then(|e| store.event_organizer(e.id).ok().flatten()),
            )
        };
        let group = adw::PreferencesGroup::builder().title(tr("Guests")).build();
        let entry = adw::EntryRow::builder()
            .title(tr("Addresses, separated by commas"))
            .build()
            .with_icon("system-users-symbolic");
        crate::recipients::attach(&entry, service);
        let names: Vec<_> = accounts.iter().map(|a| a.email.as_str()).collect();
        let account = adw::ComboRow::builder()
            .title(tr("Invite from"))
            .model(&gtk::StringList::new(&names))
            // The organizer of a meeting cannot change.
            .visible(accounts.len() > 1 && meeting.is_none())
            .build()
            .with_icon("mail-send-symbolic");
        let account_ids: Vec<i64> = accounts.iter().map(|a| a.id).collect();
        let editable = !accounts.is_empty() && organizer.is_none();
        if editable {
            group.set_description(Some(tr(
                "They get an invitation by email when you save, and a notice if the event changes.",
            )));
            group.add(&entry);
            group.add(&account);
        } else if let Some(o) = organizer {
            group.set_description(Some(&trf!(
                "Meeting organized by {}. What you change here is not sent to anyone.",
                glib::markup_escape_text(&o)
            )));
        } else {
            group.set_visible(false);
        }
        if let Some(m) = &meeting {
            let all: Vec<_> = m.guests.iter().map(|g| text(&g.address)).collect();
            entry.set_text(&all.join(", "));
            for g in &m.guests {
                group.add(&guest_row(g));
            }
        }
        Self { group, service: service.clone(), entry, account, account_ids, meeting, editable }
    }

    /// Is there anyone to write to when saving?
    fn sends(&self) -> bool {
        self.editable && (self.meeting.is_some() || !self.entry.text().trim().is_empty())
    }

    /// Makes the button say that saving also sends.
    pub fn label_button(&self, save: &gtk::Button) {
        let plain = save.label().unwrap_or_default();
        let update = {
            let (me, save) = (self.clone(), save.clone());
            move || save.set_label(if me.sends() { tr("Save and send") } else { &plain })
        };
        update();
        self.entry.connect_changed(move |_| update());
    }

    /// The addresses typed, or why they are not valid.
    pub fn check(&self) -> Result<Vec<Address>, String> {
        let groups = self.service.store().contact_groups().map_err(|e| e.to_string())?;
        parse_recipients(&self.entry.text(), &groups).map_err(|e| e.to_string())
    }

    /// Sends what is needed after saving the event and then calls `done`.
    pub fn send(
        &self,
        event_id: i64,
        guests: Vec<Address>,
        save: &gtk::Button,
        done: impl FnOnce(Result<(), String>) + 'static,
    ) {
        let account = match &self.meeting {
            Some(m) => Some(m.account_id),
            None => self.account_ids.get(self.account.selected() as usize).copied(),
        };
        let Some(account) = account.filter(|_| self.sends()) else { return done(Ok(())) };
        let (svc, save) = (self.service.clone(), save.clone());
        save.set_sensitive(false);
        glib::spawn_future_local(async move {
            let r = run_bg(async move { svc.invite(event_id, account, &guests).await }).await;
            save.set_sensitive(true);
            done(r.map(|_| ()).map_err(|e| {
                trf!("The event is saved, but the invitations could not be sent: {}", e)
            }));
        });
    }

    /// Before deleting: if there are guests, asks whether to tell them. Calls `delete` when the
    /// event can be deleted, or `failed` if they could not be told.
    pub fn before_delete(
        &self,
        parent: &impl IsA<gtk::Widget>,
        delete: impl Fn() + 'static,
        failed: impl Fn(&str) + 'static,
    ) {
        let Some(meeting) = self.meeting.as_ref().filter(|m| !m.guests.is_empty()) else {
            return delete();
        };
        let alert = adw::AlertDialog::builder()
            .heading(tr("Delete the meeting?"))
            .body(tr("The guests can get an email saying that it is cancelled."))
            .build();
        alert.add_responses(&[
            ("cancel", tr("Cancel")),
            ("quiet", tr("Delete without telling them")),
            ("notify", tr("Delete and tell them")),
        ]);
        alert.set_response_appearance("notify", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        let (svc, id) = (self.service.clone(), meeting.event_id);
        let (delete, failed) = (std::rc::Rc::new(delete), std::rc::Rc::new(failed));
        alert.connect_response(None, move |_, response| match response {
            "quiet" => delete(),
            "notify" => {
                let (svc, delete, failed) = (svc.clone(), delete.clone(), failed.clone());
                glib::spawn_future_local(async move {
                    match run_bg(async move { svc.cancel_meeting(id).await }).await {
                        Ok(()) => delete(),
                        Err(e) => failed(&trf!(
                            "The guests could not be told, so it is not deleted: {}",
                            e
                        )),
                    }
                });
            }
            _ => {}
        });
        alert.present(Some(parent));
    }
}
