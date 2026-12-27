// SPDX-License-Identifier: GPL-3.0-or-later
//! Google and Microsoft accounts: sign-in with the browser, to add an account or to authorise
//! it again. The browser has to be on the computer running Rustlook, since the provider sends it
//! back to a local port.

use crate::{ApiError, ApiResult, AppState};
use axum::{
    Extension, Json, Router, extract::State, extract::rejection::JsonRejection, http::StatusCode,
    routing::get,
};
use rustlook_core::{Account, AuthMethod, NewAccount, OAuthProvider};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Time to complete the sign-in, as in the application.
const TIMEOUT: Duration = Duration::from_secs(300);

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/oauth/providers", get(providers))
        .route("/oauth/sign-in", get(status).post(start).delete(cancel))
        .layer(Extension(Current::default()))
}

/// The last sign-in. Only one at a time: each one keeps a port open.
#[derive(Clone, Default)]
struct Current(Arc<Mutex<Option<SignIn>>>);

impl Current {
    fn lock(&self) -> MutexGuard<'_, Option<SignIn>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct SignIn {
    /// The browser's address, which tells one sign-in from another.
    url: String,
    task: Option<tokio::task::AbortHandle>,
    status: Status,
}

impl Drop for SignIn {
    fn drop(&mut self) {
        if let Some(t) = &self.task {
            t.abort();
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Status {
    Pending { url: String },
    Done { account: Box<Account> },
    Failed { error: String },
}

#[derive(Serialize)]
struct Provider {
    provider: OAuthProvider,
    /// There is a client ID for it.
    available: bool,
}

async fn providers(State(st): State<AppState>) -> Json<Vec<Provider>> {
    let all = OAuthProvider::ALL.into_iter();
    Json(
        all.map(|provider| Provider { provider, available: st.service.oauth_available(provider) })
            .collect(),
    )
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Request {
    /// Authorise an account again.
    Again { account_id: i64 },
    /// Add one.
    New { provider: OAuthProvider, email: String, display_name: Option<String> },
}

async fn start(
    State(st): State<AppState>,
    Extension(current): Extension<Current>,
    b: Result<Json<Request>, JsonRejection>,
) -> Result<(StatusCode, Json<Status>), ApiError> {
    let Json(req) = b.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let service = st.service.clone();
    let (existing, new, provider) = match req {
        Request::Again { account_id } => {
            let account = service.store().account(account_id)?;
            let AuthMethod::OAuth { provider } = account.auth else {
                return Err(ApiError(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "the account uses a password".into(),
                ));
            };
            let new = NewAccount {
                display_name: account.display_name.clone(),
                email: account.email.clone(),
                imap: account.imap.clone(),
                smtp: account.smtp.clone(),
                auth: account.auth,
                jmap: None,
            };
            (Some(account), new, provider)
        }
        Request::New { provider, email, display_name } => {
            let email = email.trim().to_string();
            let user = email.split('@').next().unwrap_or_default();
            let (imap, smtp) = provider.servers(&email);
            let new = NewAccount {
                display_name: display_name
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| user.to_string()),
                email,
                imap,
                smtp,
                auth: AuthMethod::OAuth { provider },
                jmap: None,
            };
            new.validate().map_err(rustlook_service::Error::from)?;
            (None, new, provider)
        }
    };
    if !service.oauth_available(provider) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("there is no client ID for {}: see `oauth` in the settings", provider.label()),
        ));
    }
    let auth = service.start_oauth(provider, Some(&new.email)).await?;
    let url = auth.url().to_string();
    let status = Status::Pending { url: url.clone() };

    // Kept locked until the task is in its place, or a quick one would not find it.
    let mut slot = current.lock();
    let (shared, id) = (current.clone(), url.clone());
    let task = tokio::spawn(async move {
        let result = match auth.finish(TIMEOUT).await {
            // On its own, so that cancelling does not leave the account without its tokens.
            Ok(tokens) => tokio::spawn(async move {
                match existing {
                    Some(account) => service.save_tokens(&account, &tokens).await.map(|()| account),
                    None => service.add_oauth_account(&new, &tokens).await,
                }
                .map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string())),
            Err(e) => Err(e.to_string()),
        };
        let status = match result {
            Ok(account) => Status::Done { account: Box::new(account) },
            Err(error) => Status::Failed { error },
        };
        if let Some(s) = shared.lock().as_mut().filter(|s| s.url == id) {
            s.status = status;
            s.task = None;
        }
    });
    *slot = Some(SignIn { url, task: Some(task.abort_handle()), status: status.clone() });
    Ok((StatusCode::ACCEPTED, Json(status)))
}

async fn status(Extension(current): Extension<Current>) -> ApiResult<Status> {
    match &*current.lock() {
        Some(s) => Ok(Json(s.status.clone())),
        None => Err(ApiError(StatusCode::NOT_FOUND, "not found".into())),
    }
}

/// Stops waiting for the browser, or forgets the last result.
async fn cancel(Extension(current): Extension<Current>) -> Result<StatusCode, ApiError> {
    match current.lock().take() {
        Some(_) => Ok(StatusCode::NO_CONTENT),
        None => Err(ApiError(StatusCode::NOT_FOUND, "not found".into())),
    }
}

#[cfg(test)]
#[path = "oauth_tests.rs"]
mod tests;
