// SPDX-License-Identifier: GPL-3.0-or-later
//! Meeting invitations by mail: answering the ones received and inviting others to an event.

use crate::aliases::own;
use crate::{Error, Result, Service};
use chrono::{DateTime, SubsecRound, Utc};
use rustlook_core::{
    Account, Address, Attendance, Event, Guest, Invitation, InvitationMethod, InvitationState,
    Meeting, MessageSummary, NewEvent, NewMessage, OutgoingMessage, ReceivedInvitation,
};
use rustlook_dav::itip;
use rustlook_i18n::{tr, trf};
use rustlook_mail::{invite, smtp};
use rustlook_store::InvitationRecord;

fn same(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Time of a meeting for people to read, in this computer's zone.
pub fn describe_when(start: DateTime<Utc>, end: DateTime<Utc>, all_day: bool) -> String {
    if all_day {
        let last = (end - chrono::Duration::days(1)).max(start);
        let (a, b) = (start.format("%Y-%m-%d"), last.format("%Y-%m-%d"));
        return if start == last { a.to_string() } else { format!("{a} – {b}") };
    }
    let (a, b) = (start.with_timezone(&chrono::Local), end.with_timezone(&chrono::Local));
    let until = if a.date_naive() == b.date_naive() { "%H:%M" } else { "%Y-%m-%d %H:%M" };
    format!("{} – {}", a.format("%Y-%m-%d %H:%M"), b.format(until))
}

/// What makes the guests answer again if it changes.
fn when_key(e: &NewEvent) -> String {
    let rule = e.rrule.as_deref().unwrap_or_default();
    format!("{} {} {} {rule}", e.start.to_rfc3339(), e.end.to_rfc3339(), e.all_day)
}

fn details_key(e: &NewEvent) -> String {
    [e.summary.as_str(), &e.location, &e.description].join("\n")
}

fn is_newer(r: &InvitationRecord, i: &Invitation) -> bool {
    (r.sequence, r.stamp) > (i.sequence, i.stamp)
}

impl Service {
    // ---------- Received ----------

    /// The invitation in a message, if it carries one, and what can be done with it.
    pub fn invitation(&self, message_id: i64) -> Result<Option<ReceivedInvitation>> {
        Ok(self.read_invitation(message_id)?.map(|(_, _, i)| i))
    }

    fn read_invitation(
        &self,
        message_id: i64,
    ) -> Result<Option<(Account, MessageSummary, ReceivedInvitation)>> {
        let (message, account, raw) = {
            let store = self.store();
            let m = store.message(message_id)?;
            let account = store.account(store.folder(m.folder_id)?.account_id)?;
            (m, account, store.message_raw(message_id)?)
        };
        let Some(i) = raw.and_then(|r| invite::find_calendar(&r)).and_then(|c| itip::parse(&c))
        else {
            return Ok(None);
        };
        if i.method == InvitationMethod::Reply {
            self.apply_answer(&account, message.from.as_ref(), &i)?;
        }
        let received = self.known(&account, i)?;
        Ok(Some((account, message, received)))
    }

    /// Adds what is known here about the invitation.
    fn known(&self, account: &Account, i: Invitation) -> Result<ReceivedInvitation> {
        let addresses = self.sender_addresses(account.id)?;
        let store = self.store();
        if i.method == InvitationMethod::Reply {
            let event_id = store.meeting_by_uid(account.id, &i.uid)?.map(|m| m.event_id);
            return Ok(ReceivedInvitation {
                invitation: i,
                state: InvitationState::Answer,
                response: None,
                changed: false,
                event_id,
            });
        }
        let record = store.invitation_record(account.id, &i.uid, i.recurrence_id)?;
        let own = i.organizer.as_ref().is_some_and(|o| own(&addresses, &o.email).is_some());
        let state = match &record {
            _ if own => InvitationState::Own,
            _ if i.method == InvitationMethod::Cancel => InvitationState::Cancelled,
            Some(r) if is_newer(r, &i) && r.cancelled => InvitationState::Cancelled,
            Some(r) if is_newer(r, &i) => InvitationState::Outdated,
            _ => InvitationState::Open,
        };
        // Whoever cancels must be the one who invited.
        let trusted = record
            .as_ref()
            .is_none_or(|r| i.organizer.as_ref().is_some_and(|o| same(&o.email, &r.organizer)));
        // The calendar does not keep changes to single days: those do not touch the event.
        let event_id = if i.recurrence_id.is_some() || !trusted {
            None
        } else {
            let linked = record.as_ref().and_then(|r| r.event_id);
            let id = match linked {
                Some(id) => Some(id),
                None => store.event_by_uid(&i.uid)?.map(|e| e.id),
            };
            match id {
                // Someone else's invitation cannot take over a meeting organized from here.
                Some(id) if !own && store.meeting(id)?.is_some() => None,
                id => id,
            }
        };
        let answered = record.filter(|r| r.response.is_some());
        let changed = answered.as_ref().is_some_and(|r| r.sequence < i.sequence);
        Ok(ReceivedInvitation {
            invitation: i,
            state,
            response: answered.filter(|_| !changed).and_then(|r| r.response),
            changed,
            event_id,
        })
    }

    /// Calendar where an accepted invitation goes: the account's own one if it is linked;
    /// otherwise, the first one.
    pub fn invitation_calendar(&self, account_id: i64) -> Result<Option<i64>> {
        let store = self.store();
        let linked: Vec<_> = store
            .dav_accounts()?
            .into_iter()
            .filter(|d| d.mail_account_id == Some(account_id))
            .map(|d| d.id)
            .collect();
        let calendars: Vec<_> = store.calendars()?.into_iter().filter(|c| c.events).collect();
        Ok(calendars
            .iter()
            .find(|c| c.dav_account_id.is_some_and(|d| linked.contains(&d)))
            .or(calendars.first())
            .map(|c| c.id))
    }

    /// Answers the invitation of a message: tells the organizer and puts the event in the
    /// calendar, or takes it out if declined.
    pub async fn answer_invitation(
        &self,
        message_id: i64,
        answer: Attendance,
        calendar_id: Option<i64>,
    ) -> Result<ReceivedInvitation> {
        let refuse = |m: &str| Err(Error::Action(m.into()));
        let Some((account, message, mut received)) = self.read_invitation(message_id)? else {
            return refuse(tr("the message has no invitation"));
        };
        if received.state != InvitationState::Open {
            return refuse(tr("this invitation can no longer be answered"));
        }
        if answer == Attendance::NeedsAction {
            return refuse(tr("the answer must be to accept, maybe or decline"));
        }
        let Some(organizer) = received.invitation.organizer.clone() else {
            return refuse(tr("the invitation does not say who organizes the meeting"));
        };
        let calendar = match calendar_id {
            Some(id) => Some(self.store().calendar(id)?.id),
            None => self.invitation_calendar(account.id)?,
        };
        // Google and Microsoft put invitations in the calendar by themselves: it is fetched first
        // so that the event does not end up twice.
        if received.event_id.is_none() {
            let linked = self.store().dav_accounts()?;
            for d in linked.iter().filter(|d| d.mail_account_id == Some(account.id)) {
                if let Err(e) = self.sync_dav(d.id).await {
                    tracing::warn!(error = %e, "could not sync the calendar before answering");
                }
            }
            received = self.known(&account, received.invitation)?;
        }

        let i = &received.invitation;
        let invited_as = self.invited_as(&account, i)?;
        let me = self.sender(&account, Some(&invited_as))?;
        let name = me.name.filter(|n| !n.trim().is_empty()).unwrap_or(me.email);
        let (subject, body) = match answer {
            Attendance::Accepted => (
                trf!("Accepted: {}", i.summary),
                trf!("{name} has accepted the invitation to “{}”.", name = name, i.summary),
            ),
            Attendance::Tentative => (
                trf!("Maybe: {}", i.summary),
                trf!("{name} may attend “{}”.", name = name, i.summary),
            ),
            _ => (
                trf!("Declined: {}", i.summary),
                trf!("{name} has declined the invitation to “{}”.", name = name, i.summary),
            ),
        };
        let reply = Invitation {
            method: InvitationMethod::Reply,
            stamp: Utc::now().trunc_subsecs(0),
            guests: vec![Guest {
                address: Address { name: Some(name), email: invited_as.clone() },
                status: answer,
            }],
            description: String::new(),
            ..i.clone()
        };
        let out = OutgoingMessage {
            to: vec![organizer.clone()],
            subject,
            body_text: body,
            in_reply_to: message.message_id.clone(),
            references: message.message_id.clone().into_iter().collect(),
            from: Some(invited_as),
            ..Default::default()
        };
        self.send_invitation(&account, &out, &reply).await?;

        let store = self.store();
        let event_id = if i.recurrence_id.is_some() {
            None
        } else if answer == Attendance::Declined {
            if let Some(id) = received.event_id {
                store.delete_event(id)?;
            }
            None
        } else {
            match received.event_id {
                Some(id) => {
                    update_from(&store, id, i)?;
                    Some(id)
                }
                None => match calendar {
                    Some(c) => Some(store.add_event(&event_from(c, i))?.id),
                    None => None,
                },
            }
        };
        store.save_invitation(
            account.id,
            &i.uid,
            i.recurrence_id,
            &InvitationRecord {
                organizer: organizer.email,
                sequence: i.sequence,
                stamp: i.stamp,
                response: Some(answer),
                cancelled: false,
                event_id,
            },
        )?;
        drop(store);
        received.response = Some(answer);
        received.changed = false;
        received.event_id = event_id;
        Ok(received)
    }

    /// Address of the account, or alias, as it was invited: with the same capitals, which some servers
    /// compare literally.
    fn invited_as(&self, account: &Account, i: &Invitation) -> Result<String> {
        let addresses = self.sender_addresses(account.id)?;
        Ok(i.guests
            .iter()
            .find(|g| own(&addresses, &g.address.email).is_some())
            .map(|g| g.address.email.clone())
            .unwrap_or_else(|| account.email.clone()))
    }

    /// Takes out of the calendar the event of a cancelled meeting.
    pub fn remove_cancelled(&self, message_id: i64) -> Result<()> {
        match self.invitation(message_id)? {
            Some(ReceivedInvitation {
                state: InvitationState::Cancelled,
                event_id: Some(id),
                ..
            }) => Ok(self.store().delete_event(id)?),
            _ => Err(Error::Action(tr("there is no cancelled event to remove").into())),
        }
    }

    /// Notes the answers and cancellations among the messages that have just arrived. A failure
    /// does not stop the sync.
    pub(crate) fn record_answers(&self, account_id: i64, arrived: &[(i64, NewMessage)]) {
        for (id, m) in arrived {
            if let Err(e) = self.record_answer(account_id, m) {
                tracing::warn!(message = id, error = %e, "could not note the answer to a meeting");
            }
        }
    }

    fn record_answer(&self, account_id: i64, m: &NewMessage) -> Result<()> {
        let Some(i) =
            m.raw.as_deref().and_then(invite::find_calendar).and_then(|c| itip::parse(&c))
        else {
            return Ok(());
        };
        match i.method {
            InvitationMethod::Request => Ok(()),
            InvitationMethod::Reply => {
                let account = self.store().account(account_id)?;
                self.apply_answer(&account, m.from.as_ref(), &i)
            }
            InvitationMethod::Cancel => {
                let (Some(from), Some(organizer)) = (&m.from, &i.organizer) else { return Ok(()) };
                let store = self.store();
                let old = store.invitation_record(account_id, &i.uid, i.recurrence_id)?;
                let known = old.as_ref().map_or(&organizer.email, |r| &r.organizer);
                if !same(&from.email, &organizer.email)
                    || !same(known, &organizer.email)
                    || old.as_ref().is_some_and(|r| is_newer(r, &i))
                {
                    return Ok(());
                }
                let record = InvitationRecord {
                    organizer: organizer.email.clone(),
                    sequence: i.sequence,
                    stamp: i.stamp,
                    response: old.as_ref().and_then(|r| r.response),
                    cancelled: true,
                    event_id: old.and_then(|r| r.event_id),
                };
                Ok(store.save_invitation(account_id, &i.uid, i.recurrence_id, &record)?)
            }
        }
    }

    /// Notes a guest's answer. Only the guest can answer for themselves, and only to the latest
    /// date of the meeting.
    fn apply_answer(
        &self,
        account: &Account,
        from: Option<&Address>,
        i: &Invitation,
    ) -> Result<()> {
        let (Some(from), Some(guest)) = (from, i.guests.first()) else { return Ok(()) };
        let store = self.store();
        let Some(meeting) = store.meeting_by_uid(account.id, &i.uid)? else { return Ok(()) };
        if i.recurrence_id.is_none()
            && i.sequence >= meeting.sequence
            && same(&from.email, &guest.address.email)
        {
            let at = i.stamp.min(Utc::now());
            store.set_guest_status(meeting.event_id, &from.email, guest.status, at)?;
        }
        Ok(())
    }

    // ---------- Sent ----------

    /// Sets who is invited to an event and tells them by mail, from the given account. Only
    /// those affected get a message: everyone if the event changed since the last time; otherwise,
    /// only whoever joins or is left out. Without guests, the meeting is cancelled.
    pub async fn invite(
        &self,
        event_id: i64,
        account_id: i64,
        guests: &[Address],
    ) -> Result<Option<Meeting>> {
        let (event, old, sent, organizer) = {
            let store = self.store();
            (
                store.event(event_id)?,
                store.meeting(event_id)?,
                store.meeting_sent(event_id)?.unwrap_or_default(),
                store.event_organizer(event_id)?,
            )
        };
        if let Some(o) = organizer {
            return Err(Error::Action(trf!("only the organizer ({0}) can invite others", o)));
        }
        // The organizer of a meeting cannot change.
        let account_id = old.as_ref().map_or(account_id, |m| m.account_id);
        let account = self.store().account(account_id)?;
        let addresses = self.sender_addresses(account_id)?;
        let mut wanted: Vec<Address> = Vec::new();
        for g in guests {
            let email = g.email.trim().to_string();
            if !email.contains('@') || email.contains(|c: char| c.is_whitespace() || c.is_control())
            {
                return Err(Error::Action(trf!("invalid email: {e}", e = email)));
            }
            if own(&addresses, &email).is_none() && !wanted.iter().any(|w| same(&w.email, &email)) {
                wanted.push(Address { name: g.name.clone(), email });
            }
        }
        if wanted.is_empty() {
            self.cancel_meeting(event_id).await?;
            return Ok(None);
        }

        let mut meeting = old.unwrap_or_else(|| Meeting {
            event_id,
            account_id,
            uid: event.event.uid.clone(),
            sequence: -1,
            guests: Vec::new(),
        });
        let (gone, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut meeting.guests)
            .into_iter()
            .partition(|g| !wanted.iter().any(|w| same(&w.email, &g.address.email)));
        meeting.guests = stay;
        if !gone.is_empty() {
            self.send_cancellation(&account, &event, &meeting, &gone).await?;
            // Stored right away: if the next step fails, they are not told twice.
            self.store().save_meeting(&meeting, (&sent.0, &sent.1))?;
        }

        let (when, details) = (when_key(&event.event), details_key(&event.event));
        let moved = meeting.sequence < 0 || sent.0 != when;
        let everyone = moved || sent.1 != details;
        if moved {
            meeting.sequence += 1;
        }
        let known = std::mem::take(&mut meeting.guests);
        let mut to = Vec::new();
        for w in wanted {
            let old = known.iter().find(|g| same(&g.address.email, &w.email));
            if everyone || old.is_none() {
                to.push(w.clone());
            }
            let status = old.filter(|_| !moved).map(|g| g.status).unwrap_or_default();
            meeting.guests.push(Guest { address: w, status });
        }
        if !to.is_empty() {
            let i = invitation_for(&account, &event, &meeting, InvitationMethod::Request);
            let subject = if known.is_empty() {
                trf!("Invitation: {}", i.summary)
            } else {
                trf!("Updated invitation: {}", i.summary)
            };
            let out = OutgoingMessage {
                to,
                subject,
                body_text: body_of(&i, &trf!("{} invites you to this meeting:", sender(&account))),
                ..Default::default()
            };
            self.send_invitation(&account, &out, &i).await?;
        }
        self.store().save_meeting(&meeting, (&when, &details))?;
        Ok(Some(meeting))
    }

    /// Tells the guests that the meeting is cancelled. The event stays in the calendar.
    pub async fn cancel_meeting(&self, event_id: i64) -> Result<()> {
        let (event, meeting) = {
            let store = self.store();
            (store.event(event_id)?, store.meeting(event_id)?)
        };
        let Some(mut meeting) = meeting else { return Ok(()) };
        let account = self.store().account(meeting.account_id)?;
        let guests = meeting.guests.clone();
        meeting.sequence += 1;
        if !guests.is_empty() {
            self.send_cancellation(&account, &event, &meeting, &guests).await?;
        }
        self.store().delete_meeting(event_id)?;
        Ok(())
    }

    async fn send_cancellation(
        &self,
        account: &Account,
        event: &Event,
        meeting: &Meeting,
        guests: &[Guest],
    ) -> Result<()> {
        let mut i = invitation_for(account, event, meeting, InvitationMethod::Cancel);
        i.guests = guests.to_vec();
        let out = OutgoingMessage {
            to: guests.iter().map(|g| g.address.clone()).collect(),
            subject: trf!("Cancelled: {}", i.summary),
            body_text: body_of(&i, &trf!("{} has cancelled this meeting:", sender(account))),
            ..Default::default()
        };
        self.send_invitation(account, &out, &i).await
    }

    async fn send_invitation(
        &self,
        account: &Account,
        out: &OutgoingMessage,
        i: &Invitation,
    ) -> Result<()> {
        let from = self.sender(account, out.from.as_deref())?;
        let ics = itip::to_ics(i, &crate::calendar::local_tz());
        let mut message = invite::build(&from, out, i.method, &ics)?;
        if self.settings().compose.user_agent {
            smtp::add_user_agent(&mut message);
        }
        self.deliver(account, &message, out.in_reply_to.as_deref()).await?;
        Ok(())
    }
}

fn sender(account: &Account) -> &str {
    let name = account.display_name.trim();
    if name.is_empty() { &account.email } else { name }
}

fn invitation_for(
    account: &Account,
    event: &Event,
    meeting: &Meeting,
    method: InvitationMethod,
) -> Invitation {
    let e = &event.event;
    let name = Some(account.display_name.trim().to_string()).filter(|n| !n.is_empty());
    Invitation {
        method,
        uid: meeting.uid.clone(),
        sequence: meeting.sequence.max(0),
        stamp: Utc::now().trunc_subsecs(0),
        organizer: Some(Address { name, email: account.email.clone() }),
        guests: meeting.guests.clone(),
        summary: e.summary.clone(),
        description: e.description.clone(),
        location: e.location.clone(),
        start: e.start,
        end: e.end,
        all_day: e.all_day,
        rrule: e.rrule.clone(),
        recurrence_id: None,
    }
}

/// Text of the mail, for programs that do not understand invitations.
fn body_of(i: &Invitation, intro: &str) -> String {
    let mut when = describe_when(i.start, i.end, i.all_day);
    if !i.all_day {
        let offset = i.start.with_timezone(&chrono::Local).format("%:z");
        when = format!("{when} (UTC{offset})");
    }
    let mut out = format!("{intro}\n\n{}\n{}\n", i.summary, trf!("When: {}", when));
    if !i.location.is_empty() {
        out.push_str(&trf!("Where: {}", i.location));
        out.push('\n');
    }
    if !i.description.trim().is_empty() {
        out.push_str(&format!("\n{}\n", i.description.trim()));
    }
    out
}

fn event_from(calendar_id: i64, i: &Invitation) -> NewEvent {
    let summary = i.summary.trim();
    NewEvent {
        calendar_id,
        uid: i.uid.clone(),
        summary: if summary.is_empty() { tr("(no subject)").into() } else { summary.into() },
        description: i.description.clone(),
        location: i.location.clone(),
        start: i.start,
        end: i.end,
        all_day: i.all_day,
        rrule: i.rrule.clone(),
        reminder: Default::default(),
    }
}

/// Brings the event up to date with the invitation. It is left alone if the time and place are the
/// same, so as not to upload it again for nothing.
fn update_from(store: &rustlook_store::Store, id: i64, i: &Invitation) -> Result<()> {
    let old = store.event(id)?.event;
    let new = event_from(old.calendar_id, i);
    if when_key(&old) != when_key(&new)
        || old.summary != new.summary
        || old.location.trim() != new.location.trim()
    {
        store.update_event(id, &NewEvent { uid: old.uid, reminder: old.reminder, ..new })?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "invitations_tests.rs"]
mod tests;
