// SPDX-License-Identifier: GPL-3.0-or-later
//! Card of a meeting invitation in the reader: what it is about and the buttons to answer it.

use crate::run_bg;
use adw::prelude::*;
use gtk::glib;
use rustlook_core::{Address, Attendance, InvitationMethod, InvitationState, ReceivedInvitation};
use rustlook_i18n::{msg, tr, trf};
use rustlook_service::{Service, invitations::describe_when};
use std::sync::Arc;

/// Answers offered: (value, button, icon).
const ANSWERS: [(Attendance, &str, &str); 3] = [
    (Attendance::Accepted, msg!("Accept"), "emblem-ok-symbolic"),
    (Attendance::Tentative, msg!("Maybe"), "dialog-question-symbolic"),
    (Attendance::Declined, msg!("Decline"), "window-close-symbolic"),
];

fn who(a: &Address) -> String {
    match &a.name {
        Some(n) => format!("{n} <{}>", a.email),
        None => a.email.clone(),
    }
}

/// What the card says at the top: (icon, sentence).
fn headline(r: &ReceivedInvitation) -> (&'static str, String) {
    let i = &r.invitation;
    let calendar = "x-office-calendar-symbolic";
    match r.state {
        InvitationState::Answer => {
            let (name, status) =
                i.guests.first().map(|g| (who(&g.address), g.status)).unwrap_or_default();
            match status {
                Attendance::Accepted => ("emblem-ok-symbolic", trf!("{} will attend", name)),
                Attendance::Tentative => ("dialog-question-symbolic", trf!("{} may attend", name)),
                Attendance::Declined => ("window-close-symbolic", trf!("{} will not attend", name)),
                Attendance::NeedsAction => (calendar, trf!("{} has not decided yet", name)),
            }
        }
        InvitationState::Cancelled if i.recurrence_id.is_some() => (
            "dialog-warning-symbolic",
            tr("One day of this recurring meeting has been cancelled").into(),
        ),
        InvitationState::Cancelled => {
            ("dialog-warning-symbolic", tr("This meeting has been cancelled").into())
        }
        InvitationState::Outdated => {
            (calendar, tr("There is a newer version of this invitation").into())
        }
        InvitationState::Own => (calendar, tr("Meeting organized by you").into()),
        InvitationState::Open if r.changed => {
            ("dialog-warning-symbolic", tr("The meeting has changed: answer again").into())
        }
        InvitationState::Open => (
            calendar,
            match r.response {
                Some(Attendance::Accepted) => tr("You have accepted this meeting"),
                Some(Attendance::Tentative) => tr("You have answered that you may attend"),
                Some(Attendance::Declined) => tr("You have declined this meeting"),
                _ => tr("Meeting invitation"),
            }
            .into(),
        ),
    }
}

/// Place for the card in the reader. It stays hidden unless the message carries an invitation.
pub fn slot(service: &Arc<Service>, message_id: i64) -> gtk::Widget {
    let slot = adw::Bin::builder().visible(false).build();
    let (svc, weak) = (service.clone(), slot.downgrade());
    glib::spawn_future_local(async move {
        let s = svc.clone();
        match run_bg(async move { s.invitation(message_id) }).await {
            Ok(Some(r)) => {
                if let Some(slot) = weak.upgrade() {
                    show(&svc, message_id, &slot, &r);
                }
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "could not read the invitation"),
        }
    });
    slot.upcast()
}

fn show(service: &Arc<Service>, message_id: i64, slot: &adw::Bin, r: &ReceivedInvitation) {
    let i = &r.invitation;
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["card"])
        .build();
    let inside = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    card.append(&inside);

    let line = |icon: &str, text: &str, class: &str| {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.append(&gtk::Image::from_icon_name(icon));
        let label = gtk::Label::builder()
            .label(text)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .hexpand(true)
            .selectable(true)
            .build();
        if !class.is_empty() {
            label.add_css_class(class);
        }
        row.append(&label);
        inside.append(&row);
    };
    let (icon, text) = headline(r);
    line(icon, &text, "heading");
    // An answer may come without the time: its own date would mislead.
    if i.method != InvitationMethod::Reply {
        let mut when = describe_when(i.start, i.end, i.all_day);
        if i.rrule.is_some() {
            when = trf!("{} (repeats)", when);
        }
        line("document-open-recent-symbolic", &when, "");
    }
    if !i.location.trim().is_empty() && i.method != InvitationMethod::Reply {
        line("mark-location-symbolic", i.location.trim(), "");
    }
    if let Some(o) = i.organizer.as_ref().filter(|_| r.state == InvitationState::Open) {
        line("avatar-default-symbolic", &trf!("Organized by {}", who(o)), "");
    }
    if i.guests.len() > 1 {
        let names: Vec<_> = i.guests.iter().map(|g| g.address.email.as_str()).collect();
        line("system-users-symbolic", &trf!("Guests: {}", names.join(", ")), "dim-label");
    }

    let error =
        gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["error"]).visible(false).build();
    let actions = gtk::Box::builder().spacing(8).margin_top(6).build();
    if r.state == InvitationState::Open && i.organizer.is_some() {
        add_answers(service, message_id, slot, r, &actions, &error);
    }
    if r.state == InvitationState::Cancelled && r.event_id.is_some() {
        let remove = gtk::Button::builder()
            .child(&crate::icons::content("user-trash-symbolic", tr("Remove from the calendar")))
            .build();
        let (svc, slot, r, error) = (service.clone(), slot.clone(), r.clone(), error.clone());
        remove.connect_clicked(move |_| match svc.remove_cancelled(message_id) {
            Ok(()) => {
                show(&svc, message_id, &slot, &ReceivedInvitation { event_id: None, ..r.clone() })
            }
            Err(e) => {
                error.set_label(&e.to_string());
                error.set_visible(true);
            }
        });
        actions.append(&remove);
    }
    if actions.first_child().is_some() {
        inside.append(&actions);
    }
    inside.append(&error);
    slot.set_child(Some(&card));
    slot.set_visible(true);
}

fn add_answers(
    service: &Arc<Service>,
    message_id: i64,
    slot: &adw::Bin,
    r: &ReceivedInvitation,
    actions: &gtk::Box,
    error: &gtk::Label,
) {
    // Calendar to put it in, if there is a choice and it is not in one yet.
    let calendars: Vec<_> =
        service.store().calendars().unwrap_or_default().into_iter().filter(|c| c.events).collect();
    let names: Vec<_> = calendars.iter().map(|c| c.calendar.name.as_str()).collect();
    let choice = gtk::DropDown::from_strings(&names);
    choice.set_tooltip_text(Some(tr("Calendar where the meeting is added")));
    choice.set_visible(
        calendars.len() > 1 && r.event_id.is_none() && r.invitation.recurrence_id.is_none(),
    );
    let account = {
        let store = service.store();
        store.message(message_id).and_then(|m| store.folder(m.folder_id)).map(|f| f.account_id)
    };
    let default = account.ok().and_then(|a| service.invitation_calendar(a).ok().flatten());
    if let Some(i) = calendars.iter().position(|c| Some(c.id) == default) {
        choice.set_selected(i as u32);
    }

    for (answer, label, icon) in ANSWERS {
        let button = gtk::Button::builder()
            .child(&crate::icons::content(icon, tr(label)))
            .sensitive(r.response != Some(answer))
            .build();
        if answer == Attendance::Accepted && r.response.is_none() {
            button.add_css_class("suggested-action");
        }
        let calendar_ids: Vec<_> = calendars.iter().map(|c| c.id).collect();
        let (svc, slot, choice) = (service.clone(), slot.clone(), choice.clone());
        let (actions2, error) = (actions.clone(), error.clone());
        button.connect_clicked(move |_| {
            let calendar = calendar_ids.get(choice.selected() as usize).copied();
            let (svc, slot) = (svc.clone(), slot.clone());
            let (actions, error) = (actions2.clone(), error.clone());
            // One answer at a time.
            actions.set_sensitive(false);
            error.set_visible(false);
            glib::spawn_future_local(async move {
                let s = svc.clone();
                let done =
                    run_bg(async move { s.answer_invitation(message_id, answer, calendar).await })
                        .await;
                match done {
                    Ok(r) => show(&svc, message_id, &slot, &r),
                    Err(e) => {
                        error.set_label(&trf!("The answer could not be sent: {}", e));
                        error.set_visible(true);
                        actions.set_sensitive(true);
                    }
                }
            });
        });
        actions.append(&button);
    }
    actions.append(&choice);
}
