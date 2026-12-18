// SPDX-License-Identifier: GPL-3.0-or-later
//! Ajustes en el servidor de cuentas de Google (Gmail API) y Microsoft (Graph):
//! la respuesta automática se guarda allí, así contesta aunque Rustlook esté cerrado.

use crate::{Error, Result, Service};
use chrono::{Days, Local, NaiveDate, TimeZone, Utc};
use rustlook_core::{Account, AuthMethod, AutoReply, Credential, OAuthProvider};
use rustlook_oauth::{MS_SETTINGS_SCOPE, Tokens};
use rustlook_secrets::SecretKind;
use serde_json::json;

/// Direcciones base de las API (se cambian en los tests).
#[derive(Debug, Clone)]
pub struct CloudEndpoints {
    pub gmail: String,
    pub graph: String,
    /// Principal CalDAV de Google: se le añade `{email}/user`.
    pub google_caldav: String,
    /// Principales CardDAV de Google: se le añade `{email}/`.
    pub google_carddav: String,
}

impl Default for CloudEndpoints {
    fn default() -> Self {
        Self {
            gmail: "https://gmail.googleapis.com".into(),
            graph: "https://graph.microsoft.com".into(),
            google_caldav: "https://apidata.googleusercontent.com/caldav/v2/".into(),
            google_carddav: "https://www.googleapis.com/carddav/v1/principals/".into(),
        }
    }
}

/// Fin de la respuesta automática: el día siguiente a `until`, a las 00:00 hora local.
fn end_of(until: NaiveDate) -> chrono::DateTime<Utc> {
    let next = until.checked_add_days(Days::new(1)).unwrap_or(until).and_hms_opt(0, 0, 0).unwrap();
    Local
        .from_local_datetime(&next)
        .earliest()
        .map(|d| d.to_utc())
        .unwrap_or_else(|| next.and_utc())
}

/// Cuerpo de `PUT /gmail/v1/users/me/settings/vacation`.
pub(crate) fn gmail_vacation(a: &AutoReply) -> serde_json::Value {
    let mut v = json!({
        "enableAutoReply": a.enabled,
        "responseSubject": a.subject,
        "responseBodyPlainText": a.body,
        "restrictToContacts": false,
        "restrictToDomain": false,
    });
    if let Some(u) = a.until {
        v["endTime"] = end_of(u).timestamp_millis().to_string().into();
    }
    v
}

/// Cuerpo de `PATCH /v1.0/me/mailboxSettings`. Graph no tiene asunto propio.
pub(crate) fn graph_mailbox_settings(a: &AutoReply) -> serde_json::Value {
    let fmt = |d: chrono::DateTime<Utc>| {
        json!({
            "dateTime": d.format("%Y-%m-%dT%H:%M:%S").to_string(),
            "timeZone": "UTC",
        })
    };
    let mut s = json!({
        "status": "disabled",
        "externalAudience": "all",
        "externalReplyMessage": a.body,
        "internalReplyMessage": a.body,
    });
    if a.enabled {
        match a.until {
            None => s["status"] = "alwaysEnabled".into(),
            Some(u) => {
                s["status"] = "scheduled".into();
                s["scheduledStartDateTime"] = fmt(Utc::now());
                s["scheduledEndDateTime"] = fmt(end_of(u));
            }
        }
    }
    json!({ "automaticRepliesSetting": s })
}

impl Service {
    /// Cambia las direcciones de las API (tests con servidores falsos).
    #[doc(hidden)]
    pub fn set_cloud_endpoints(&self, e: CloudEndpoints) {
        *self.cloud.write().unwrap_or_else(|e| e.into_inner()) = e;
    }

    pub(crate) fn endpoints(&self) -> CloudEndpoints {
        self.cloud.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Guarda la respuesta automática. En cuentas de Google y Microsoft se aplica
    /// también en el servidor (solo si cambió, para no pisar lo que haya allí).
    pub async fn set_autoreply(&self, account_id: i64, a: &AutoReply) -> Result<()> {
        let (account, current) = {
            let store = self.store();
            (store.account(account_id)?, store.autoreply(account_id)?)
        };
        if a.enabled && a.body.trim().is_empty() {
            return Err(rustlook_core::Error::Invalid(
                "escribe el texto de la respuesta automática".into(),
            )
            .into());
        }
        if let AuthMethod::OAuth { provider } = account.auth
            && current != *a
        {
            self.push_autoreply(&account, provider, a).await?;
        }
        self.store().set_autoreply(account_id, a)?;
        Ok(())
    }

    async fn push_autoreply(
        &self,
        account: &Account,
        provider: OAuthProvider,
        a: &AutoReply,
    ) -> Result<()> {
        let http = reqwest::Client::new();
        let ep = self.endpoints();
        let req = match provider {
            OAuthProvider::Google => {
                let Credential::OAuth2(token) = self.account_credential(account).await? else {
                    unreachable!("las cuentas OAuth dan un token");
                };
                http.put(format!("{}/gmail/v1/users/me/settings/vacation", ep.gmail))
                    .bearer_auth(token)
                    .json(&gmail_vacation(a))
            }
            OAuthProvider::Microsoft => {
                let token = self.graph_token(account).await?;
                http.patch(format!("{}/v1.0/me/mailboxSettings", ep.graph))
                    .bearer_auth(token)
                    .json(&graph_mailbox_settings(a))
            }
        };
        let resp = req.send().await.map_err(rustlook_oauth::Error::from)?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        // Cuentas autorizadas antes de pedir este permiso: hay que volver a autorizar.
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(Error::ReauthRequired(account.id));
        }
        let body = resp.text().await.unwrap_or_default();
        Err(rustlook_oauth::Error::Provider(format!("HTTP {status}: {body}")).into())
    }

    /// Token de Microsoft Graph, obtenido con el de refresco guardado. Si Microsoft
    /// entrega otro de refresco, se guarda (el de acceso al correo no cambia).
    pub(crate) async fn graph_token(&self, account: &Account) -> Result<String> {
        let _guard = self.oauth_refresh.lock().await;
        let kind = SecretKind::OAuthTokens { account_id: account.id };
        let json = self.secrets.get(&kind).await?.ok_or(Error::MissingPassword(account.id))?;
        let mut stored: Tokens =
            serde_json::from_str(&json).map_err(|_| Error::MissingPassword(account.id))?;
        let rt = stored.refresh_token.clone().ok_or(Error::ReauthRequired(account.id))?;
        let client = self.oauth_client(OAuthProvider::Microsoft)?;
        let scope = format!(
            "{MS_SETTINGS_SCOPE} {} {} offline_access",
            rustlook_oauth::MS_CALENDARS_SCOPE,
            rustlook_oauth::MS_CONTACTS_SCOPE
        );
        let graph = match rustlook_oauth::refresh_scoped(&client, &rt, Some(&scope)).await {
            Ok(t) => t,
            // Falta el permiso (cuenta autorizada antes) o el acceso fue retirado.
            Err(rustlook_oauth::Error::Provider(m))
                if m.starts_with("invalid_grant") || m.starts_with("invalid_scope") =>
            {
                return Err(Error::ReauthRequired(account.id));
            }
            Err(e) => return Err(e.into()),
        };
        if graph.refresh_token.as_deref() != Some(rt.as_str()) {
            stored.refresh_token = graph.refresh_token.clone();
            self.save_tokens(account, &stored).await?;
        }
        Ok(graph.access_token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ar(enabled: bool, until: Option<NaiveDate>) -> AutoReply {
        AutoReply { enabled, subject: "Fuera".into(), body: "Vuelvo el lunes".into(), until }
    }

    #[test]
    fn gmail_body() {
        let v = gmail_vacation(&ar(true, None));
        assert_eq!(v["enableAutoReply"], true);
        assert_eq!(v["responseSubject"], "Fuera");
        assert!(v.get("endTime").is_none());
        let d = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let v = gmail_vacation(&ar(true, Some(d)));
        let end: i64 = v["endTime"].as_str().unwrap().parse().unwrap();
        // Fin: 1 de enero a las 00:00 hora local (±14 h respecto a UTC).
        let jan1 = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
        assert!((end - jan1.and_utc().timestamp_millis()).abs() <= 14 * 3600 * 1000);
    }

    #[test]
    fn graph_body() {
        let v = graph_mailbox_settings(&ar(false, None));
        assert_eq!(v["automaticRepliesSetting"]["status"], "disabled");
        let v = graph_mailbox_settings(&ar(true, None));
        assert_eq!(v["automaticRepliesSetting"]["status"], "alwaysEnabled");
        assert_eq!(v["automaticRepliesSetting"]["externalReplyMessage"], "Vuelvo el lunes");
        let d = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let s = &graph_mailbox_settings(&ar(true, Some(d)))["automaticRepliesSetting"];
        assert_eq!(s["status"], "scheduled");
        assert_eq!(s["scheduledEndDateTime"]["timeZone"], "UTC");
        assert!(s["scheduledEndDateTime"]["dateTime"].as_str().unwrap().starts_with("20"));
    }
}
