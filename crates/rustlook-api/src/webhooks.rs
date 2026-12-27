// SPDX-License-Identifier: GPL-3.0-or-later
//! Routes for the webhooks.

use crate::{ApiError, ApiResult, AppState, TokenId, with_store};
use axum::{
    Extension, Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use rustlook_core::{NewWebhook, Webhook, WebhookAttempt};
use serde::Serialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/webhooks", get(list).post(add))
        .route("/webhooks/{id}", get(read).put(update).delete(remove))
        .route("/webhooks/{id}/test", post(test))
}

fn body(b: Result<Json<NewWebhook>, JsonRejection>) -> Result<NewWebhook, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

async fn list(State(st): State<AppState>) -> ApiResult<Vec<Webhook>> {
    with_store(&st, |s| s.webhooks())
}

#[derive(Serialize)]
struct Created {
    #[serde(flatten)]
    webhook: Webhook,
    /// Only here: afterwards it can only be seen in Preferences.
    secret: String,
}

async fn add(
    State(st): State<AppState>,
    Extension(token): Extension<TokenId>,
    b: Result<Json<NewWebhook>, JsonRejection>,
) -> Result<(StatusCode, Json<Created>), ApiError> {
    let (webhook, secret) = st.service.add_webhook(body(b)?, token.0)?;
    Ok((StatusCode::CREATED, Json(Created { webhook, secret })))
}

async fn read(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Webhook> {
    with_store(&st, |s| s.webhook(id))
}

async fn update(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Extension(token): Extension<TokenId>,
    b: Result<Json<NewWebhook>, JsonRejection>,
) -> ApiResult<Webhook> {
    Ok(Json(st.service.update_webhook(id, body(b)?, token.0)?))
}

async fn remove(State(st): State<AppState>, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    st.service.store().delete_webhook(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn test(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<WebhookAttempt> {
    Ok(Json(st.service.test_webhook(id).await?))
}

#[cfg(test)]
#[path = "webhooks_tests.rs"]
mod tests;
