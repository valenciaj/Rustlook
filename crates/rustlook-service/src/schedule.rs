// SPDX-License-Identifier: GPL-3.0-or-later
//! Send later, undo send and follow-up reminders.
//!
//! Scheduled messages go out while Rustlook is open: the interface
//! calls [`Service::send_due_scheduled`] and [`Service::check_follow_ups`]
//! regularly. If the computer was off at the planned time, they go out on opening.

use crate::send::SendReport;
use crate::{Result, Service};
use chrono::{DateTime, Duration, Utc};
use rustlook_core::{
    FollowUp, NewScheduled, OutgoingMessage, ScheduledMessage, check_follow_up_days,
};
use rustlook_i18n::tr;

/// Result of a scheduled message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledOutcome {
    pub id: i64,
    pub account_id: i64,
    pub subject: String,
    /// `Ok` with the send report, or the error.
    pub result: std::result::Result<SendReport, String>,
    /// If it failed: `true` when it will not be retried any more (out of attempts).
    pub gave_up: bool,
    /// It was a normal message held back so it could be undone (no need to notify if it goes well).
    pub undo_delay: bool,
}

/// Wait before retry `n` (1, 2, 4… minutes, up to one hour).
fn retry_delay(attempt: u32) -> Duration {
    Duration::minutes(1i64 << attempt.min(6)).min(Duration::hours(1))
}

impl Service {
    /// Schedules a message for `send_at`. A time in the past goes out on the next check.
    pub async fn schedule_message(
        &self,
        account_id: i64,
        new: &NewScheduled,
    ) -> Result<ScheduledMessage> {
        new.message.validate()?;
        check_follow_up_days(new.follow_up_days)?;
        let store = self.store();
        store.account(account_id)?;
        Ok(store.add_scheduled(account_id, new)?)
    }

    /// Send with "undo": scheduled `undo_seconds` from now (settings). With 0 seconds it is sent
    /// immediately and the scheduled message is returned as `None`.
    pub async fn send_or_delay(
        &self,
        account_id: i64,
        out: &OutgoingMessage,
        follow_up_days: Option<u32>,
    ) -> Result<(Option<ScheduledMessage>, Option<SendReport>)> {
        let undo = self.settings().send_later.undo_seconds;
        if undo == 0 {
            let r = self.send_tracked(account_id, out, follow_up_days).await?;
            return Ok((None, Some(r)));
        }
        let new = NewScheduled {
            send_at: Utc::now() + Duration::seconds(i64::from(undo)),
            message: out.clone(),
            follow_up_days,
        };
        Ok((Some(self.schedule_message(account_id, &new).await?), None))
    }

    /// Sends now and, if requested, records a reminder in case nobody replies.
    pub async fn send_tracked(
        &self,
        account_id: i64,
        out: &OutgoingMessage,
        follow_up_days: Option<u32>,
    ) -> Result<SendReport> {
        check_follow_up_days(follow_up_days)?;
        let sent = self.send_message(account_id, out).await;
        if let Err(e) = &sent
            && !matches!(e, crate::Error::Invalid(_))
        {
            self.webhook_send_failed(account_id, out, &e.to_string());
        }
        let report = sent?;
        if let (Some(days), Some(mid)) = (follow_up_days, &report.message_id)
            && let Err(e) = self.track_follow_up(account_id, mid, out, days)
        {
            tracing::warn!(error = %e, "sent, but the follow-up could not be recorded");
        }
        Ok(report)
    }

    /// Records the follow-up of an already sent message.
    pub fn track_follow_up(
        &self,
        account_id: i64,
        message_id: &str,
        out: &OutgoingMessage,
        days: u32,
    ) -> Result<FollowUp> {
        check_follow_up_days(Some(days))?;
        let now = Utc::now();
        let recipients: Vec<_> = out.to.iter().chain(&out.cc).cloned().collect();
        Ok(self.store().add_follow_up(
            account_id,
            message_id,
            &out.subject,
            &recipients,
            now,
            now + Duration::days(i64::from(days)),
        )?)
    }

    pub fn scheduled_messages(&self) -> Result<Vec<ScheduledMessage>> {
        Ok(self.store().scheduled_messages()?)
    }

    /// Changes the time of a scheduled message (also reactivates a failed one).
    pub fn reschedule(&self, id: i64, send_at: DateTime<Utc>) -> Result<ScheduledMessage> {
        Ok(self.store().reschedule(id, send_at)?)
    }

    /// Cancels a scheduled message and returns its content (to edit it again).
    pub fn cancel_scheduled(&self, id: i64) -> Result<OutgoingMessage> {
        Ok(self.store().delete_scheduled(id)?)
    }

    /// Sends a scheduled message now, without waiting for its time.
    pub async fn send_scheduled_now(&self, id: i64) -> Result<ScheduledOutcome> {
        self.store().reschedule(id, Utc::now())?;
        self.run_scheduled(id).await?.ok_or_else(|| {
            crate::Error::Action(tr("the message was already being sent or was cancelled").into())
        })
    }

    /// Sends the scheduled messages whose time has come. Failures are retried later up to
    /// `send_later.max_attempts`; after that they are left as failed.
    pub async fn send_due_scheduled(&self) -> Result<Vec<ScheduledOutcome>> {
        let due = self.store().due_scheduled(Utc::now())?;
        let mut out = Vec::new();
        for id in due {
            if let Some(o) = self.run_scheduled(id).await? {
                out.push(o);
            }
        }
        Ok(out)
    }

    /// `None` if someone else already took it (or it was cancelled in between).
    async fn run_scheduled(&self, id: i64) -> Result<Option<ScheduledOutcome>> {
        if !self.store().claim_scheduled(id)? {
            return Ok(None);
        }
        let s = self.store().scheduled(id)?;
        let res = self.send_message(s.account_id, &s.message).await;
        let mut outcome = ScheduledOutcome {
            id,
            account_id: s.account_id,
            subject: s.message.subject.clone(),
            result: Err(String::new()),
            gave_up: false,
            undo_delay: s.attempts == 0 && s.send_at - s.created_at <= Duration::seconds(61),
        };
        match res {
            Ok(report) => {
                self.store().finish_scheduled(id)?;
                if let (Some(days), Some(mid)) = (s.follow_up_days, &report.message_id)
                    && let Err(e) = self.track_follow_up(s.account_id, mid, &s.message, days)
                {
                    tracing::warn!(error = %e, "could not record the follow-up");
                }
                outcome.result = Ok(report);
            }
            Err(e) => {
                let msg = e.to_string();
                let attempt = s.attempts + 1;
                let max = self.settings().send_later.max_attempts;
                // An invalid message is not fixed by retrying.
                let permanent = matches!(e, crate::Error::Invalid(_));
                outcome.gave_up = permanent || attempt >= max;
                let retry = (!outcome.gave_up).then(|| Utc::now() + retry_delay(attempt));
                self.store().scheduled_failed(id, &msg, retry)?;
                if outcome.gave_up {
                    self.webhook_send_failed(s.account_id, &s.message, &msg);
                }
                tracing::warn!(id, attempt, error = %msg, "a scheduled message failed");
                outcome.result = Err(msg);
            }
        }
        Ok(Some(outcome))
    }

    // ---- Follow-ups ----

    /// Open follow-ups (or all of them).
    pub fn follow_ups(&self, open_only: bool) -> Result<Vec<FollowUp>> {
        Ok(self.store().follow_ups(Utc::now(), open_only)?)
    }

    /// Marks as answered those with a reply, cleans up the old ones and returns those that have
    /// just fallen due without a reply (only once each). If so configured, stars the sent copy of
    /// the overdue ones.
    pub async fn check_follow_ups(&self) -> Result<Vec<FollowUp>> {
        let conf = self.settings().follow_up;
        let now = Utc::now();
        let due = {
            let store = self.store();
            store.resolve_replied_follow_ups()?;
            store.purge_follow_ups(now - Duration::days(i64::from(conf.keep_done_days)))?;
            store.take_due_follow_ups(now)?
        };
        if conf.flag_when_due {
            for f in &due {
                let found = self.store().find_by_message_id(f.account_id, &f.message_id)?;
                for (id, flags) in found {
                    if flags.flagged {
                        continue;
                    }
                    let flags = rustlook_core::Flags { flagged: true, ..flags };
                    if let Err(e) = self.set_message_flags(id, flags).await {
                        tracing::warn!(error = %e, "could not star the overdue follow-up");
                    }
                }
            }
        }
        Ok(due)
    }

    pub fn dismiss_follow_up(&self, id: i64) -> Result<()> {
        Ok(self.store().dismiss_follow_up(id)?)
    }

    /// Snoozes a follow-up for `days` days from now.
    pub fn snooze_follow_up(&self, id: i64, days: u32) -> Result<FollowUp> {
        check_follow_up_days(Some(days))?;
        let store = self.store();
        let now = Utc::now();
        store.snooze_follow_up(id, now + Duration::days(i64::from(days)))?;
        Ok(store.follow_up(id, now)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlook_core::config::Config;
    use rustlook_core::{
        Address, FollowUpStatus, NewAccount, ScheduleStatus, Security, ServerConfig,
    };
    use rustlook_secrets::MemorySecrets;
    use std::sync::Arc;

    /// Service with an account whose SMTP refuses the connection instantly.
    async fn service() -> (Service, i64) {
        let svc = Service::in_memory(Arc::new(MemorySecrets::default())).unwrap();
        let s = ServerConfig {
            host: "127.0.0.1".into(),
            port: 1,
            security: Security::Tls,
            username: "u".into(),
        };
        let acc = svc
            .add_account(
                &NewAccount {
                    auth: Default::default(),
                    display_name: "Ana".into(),
                    email: "ana@example.com".into(),
                    imap: s.clone(),
                    smtp: s,
                    jmap: None,
                },
                "pw",
            )
            .await
            .unwrap();
        (svc, acc.id)
    }

    fn msg() -> OutgoingMessage {
        OutgoingMessage {
            to: vec![Address { name: None, email: "pepe@example.org".into() }],
            subject: "Hola".into(),
            body_text: "¿Qué tal?".into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn failed_sends_retry_then_give_up() {
        let (svc, acc) = service().await;
        let mut cfg = Config::default();
        cfg.send_later.max_attempts = 2;
        svc.set_settings(&cfg);
        // Not scheduled without recipients.
        let bad = NewScheduled {
            send_at: Utc::now(),
            message: OutgoingMessage::default(),
            follow_up_days: None,
        };
        assert!(svc.schedule_message(acc, &bad).await.is_err());
        let later = NewScheduled {
            send_at: Utc::now() + Duration::hours(1),
            message: msg(),
            follow_up_days: Some(3),
        };
        let s = svc.schedule_message(acc, &later).await.unwrap();
        assert!(svc.send_due_scheduled().await.unwrap().is_empty());

        // Send now: fails (there is no server) and will be retried.
        let o = svc.send_scheduled_now(s.id).await.unwrap();
        assert!(o.result.is_err() && !o.gave_up, "{o:?}");
        let s1 = svc.store().scheduled(s.id).unwrap();
        assert_eq!((s1.status, s1.attempts), (ScheduleStatus::Pending, 1));
        assert!(s1.send_at > Utc::now());
        // With a single attempt allowed, it gives up (send now restarts the count from zero).
        cfg.send_later.max_attempts = 1;
        svc.set_settings(&cfg);
        let o = svc.send_scheduled_now(s.id).await.unwrap();
        assert!(o.gave_up);
        assert_eq!(svc.store().scheduled(s.id).unwrap().status, ScheduleStatus::Failed);
        assert!(svc.follow_ups(true).unwrap().is_empty());
        assert_eq!(svc.cancel_scheduled(s.id).unwrap().subject, "Hola");
        assert!(svc.scheduled_messages().unwrap().is_empty());
    }

    #[tokio::test]
    async fn undo_window_and_follow_ups() {
        let (svc, acc) = service().await;
        let mut cfg = Config::default();
        cfg.send_later.undo_seconds = 10;
        cfg.follow_up.flag_when_due = false;
        svc.set_settings(&cfg);
        let (sched, sent) = svc.send_or_delay(acc, &msg(), Some(2)).await.unwrap();
        let sched = sched.unwrap();
        assert!(sent.is_none());
        assert!(sched.send_at > Utc::now() + Duration::seconds(5));
        assert_eq!(sched.follow_up_days, Some(2));
        // Undo = cancel before it goes out.
        svc.cancel_scheduled(sched.id).unwrap();

        let f = svc.track_follow_up(acc, "<x@ana>", &msg(), 2).unwrap();
        assert_eq!(f.status, FollowUpStatus::Waiting);
        assert!(svc.check_follow_ups().await.unwrap().is_empty());
        svc.store().snooze_follow_up(f.id, Utc::now() - Duration::minutes(1)).unwrap();
        let due = svc.check_follow_ups().await.unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].status, FollowUpStatus::Due);
        assert!(svc.check_follow_ups().await.unwrap().is_empty());
        let f = svc.snooze_follow_up(f.id, 1).unwrap();
        assert_eq!(f.status, FollowUpStatus::Waiting);
        svc.dismiss_follow_up(f.id).unwrap();
        assert!(svc.follow_ups(true).unwrap().is_empty());
    }

    #[test]
    fn retry_backoff() {
        assert_eq!(retry_delay(1), Duration::minutes(2));
        assert_eq!(retry_delay(3), Duration::minutes(8));
        assert_eq!(retry_delay(10), Duration::hours(1));
    }
}
