// SPDX-License-Identifier: GPL-3.0-or-later
//! Snoozed message routes.

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, put},
};
use chrono::{DateTime, Utc};
use rustlook_core::MessageSummary;
use serde::Deserialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/snoozed", get(list))
        .route("/messages/{id}/snooze", put(snooze).delete(unsnooze))
}

async fn list(State(st): State<AppState>) -> ApiResult<Vec<MessageSummary>> {
    with_store(&st, |s| s.snoozed_messages())
}

#[derive(Deserialize)]
struct Until {
    until: DateTime<Utc>,
}

async fn snooze(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<Until>, JsonRejection>,
) -> ApiResult<MessageSummary> {
    let Json(b) = b.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    change(&st, id, Some(b.until))
}

async fn unsnooze(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<MessageSummary> {
    change(&st, id, None)
}

fn change(st: &AppState, id: i64, until: Option<DateTime<Utc>>) -> ApiResult<MessageSummary> {
    st.service.store().message(id)?;
    let report = st.service.snooze_messages(&[id], until)?;
    if let Some(reason) = report.errors.into_iter().next() {
        return Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, reason));
    }
    with_store(st, |s| s.message(id))
}
