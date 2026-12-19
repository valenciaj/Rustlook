// SPDX-License-Identifier: GPL-3.0-or-later
//! Enviar más tarde, deshacer el envío y recordatorios de seguimiento.
//!
//! Los envíos programados salen mientras Rustlook está abierto: la interfaz
//! llama a [`Service::send_due_scheduled`] y a [`Service::check_follow_ups`]
//! cada poco. Si el equipo estaba apagado a la hora prevista, salen al abrir.

use crate::send::SendReport;
use crate::{Result, Service};
use chrono::{DateTime, Duration, Utc};
use rustlook_core::{
    FollowUp, NewScheduled, OutgoingMessage, ScheduledMessage, check_follow_up_days,
};

/// Resultado de un envío programado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledOutcome {
    pub id: i64,
    pub account_id: i64,
    pub subject: String,
    /// `Ok` con el informe del envío, o el error.
    pub result: std::result::Result<SendReport, String>,
    /// Si falló: `true` cuando ya no se reintentará (agotó los intentos).
    pub gave_up: bool,
    /// Era un envío normal retenido para poder deshacerlo (no hace falta avisar si sale bien).
    pub undo_delay: bool,
}

/// Espera antes del reintento `n` (1, 2, 4… minutos, hasta una hora).
fn retry_delay(attempt: u32) -> Duration {
    Duration::minutes(1i64 << attempt.min(6)).min(Duration::hours(1))
}

impl Service {
    /// Programa un mensaje para `send_at`. Una hora pasada sale en la siguiente comprobación.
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

    /// Envío con «deshacer»: se programa para dentro de `undo_seconds` (ajustes).
    /// Con 0 segundos se envía al momento y devuelve `None` en el programado.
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

    /// Envía ya y, si se pide, apunta un recordatorio por si no contestan.
    pub async fn send_tracked(
        &self,
        account_id: i64,
        out: &OutgoingMessage,
        follow_up_days: Option<u32>,
    ) -> Result<SendReport> {
        check_follow_up_days(follow_up_days)?;
        let report = self.send_message(account_id, out).await?;
        if let (Some(days), Some(mid)) = (follow_up_days, &report.message_id)
            && let Err(e) = self.track_follow_up(account_id, mid, out, days)
        {
            tracing::warn!(error = %e, "enviado, pero no se pudo apuntar el seguimiento");
        }
        Ok(report)
    }

    /// Apunta el seguimiento de un mensaje ya enviado.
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

    /// Cambia la hora de un programado (también reactiva uno fallido).
    pub fn reschedule(&self, id: i64, send_at: DateTime<Utc>) -> Result<ScheduledMessage> {
        Ok(self.store().reschedule(id, send_at)?)
    }

    /// Cancela un programado y devuelve el mensaje (para volver a editarlo).
    pub fn cancel_scheduled(&self, id: i64) -> Result<OutgoingMessage> {
        Ok(self.store().delete_scheduled(id)?)
    }

    /// Envía ya un programado, sin esperar a su hora.
    pub async fn send_scheduled_now(&self, id: i64) -> Result<ScheduledOutcome> {
        self.store().reschedule(id, Utc::now())?;
        self.run_scheduled(id).await?.ok_or_else(|| {
            crate::Error::Action("el mensaje ya se estaba enviando o se canceló".into())
        })
    }

    /// Envía los programados cuya hora llegó. Los fallos se reintentan más tarde
    /// hasta `send_later.max_attempts`; después quedan como fallidos.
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

    /// `None` si otro ya lo cogió (o se canceló entre medias).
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
                    tracing::warn!(error = %e, "no se pudo apuntar el seguimiento");
                }
                outcome.result = Ok(report);
            }
            Err(e) => {
                let msg = e.to_string();
                let attempt = s.attempts + 1;
                let max = self.settings().send_later.max_attempts;
                // Un mensaje no válido no se arregla reintentando.
                let permanent = matches!(e, crate::Error::Invalid(_));
                outcome.gave_up = permanent || attempt >= max;
                let retry = (!outcome.gave_up).then(|| Utc::now() + retry_delay(attempt));
                self.store().scheduled_failed(id, &msg, retry)?;
                tracing::warn!(id, attempt, error = %msg, "falló un envío programado");
                outcome.result = Err(msg);
            }
        }
        Ok(Some(outcome))
    }

    // ---- Seguimientos ----

    /// Seguimientos abiertos (o todos).
    pub fn follow_ups(&self, open_only: bool) -> Result<Vec<FollowUp>> {
        Ok(self.store().follow_ups(Utc::now(), open_only)?)
    }

    /// Da por contestados los que tienen respuesta, limpia los viejos y devuelve
    /// los que acaban de vencer sin respuesta (una sola vez cada uno). Si así se
    /// configura, marca con estrella la copia enviada de los vencidos.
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
                        tracing::warn!(error = %e, "no se pudo marcar el seguimiento vencido");
                    }
                }
            }
        }
        Ok(due)
    }

    pub fn dismiss_follow_up(&self, id: i64) -> Result<()> {
        Ok(self.store().dismiss_follow_up(id)?)
    }

    /// Pospone un seguimiento `days` días desde ahora.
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

    /// Servicio con una cuenta cuyo SMTP rechaza la conexión al instante.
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
        // Sin destinatarios no se programa.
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

        // Enviar ya: falla (no hay servidor) y se reintentará.
        let o = svc.send_scheduled_now(s.id).await.unwrap();
        assert!(o.result.is_err() && !o.gave_up, "{o:?}");
        let s1 = svc.store().scheduled(s.id).unwrap();
        assert_eq!((s1.status, s1.attempts), (ScheduleStatus::Pending, 1));
        assert!(s1.send_at > Utc::now());
        // Con un solo intento permitido, se rinde (enviar ya empieza la cuenta de cero).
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
        // Deshacer = cancelar antes de que salga.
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
