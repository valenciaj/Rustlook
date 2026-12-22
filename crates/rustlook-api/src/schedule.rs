// SPDX-License-Identifier: GPL-3.0-or-later
//! Send later and follow-up routes.

use crate::{ApiError, ApiResult, AppState};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use rustlook_core::{FollowUp, NewScheduled, OutgoingMessage, ScheduledMessage};
use serde::{Deserialize, Serialize};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/scheduled", get(list))
        .route("/accounts/{id}/scheduled", post(create))
        .route("/scheduled/{id}", get(one).patch(reschedule).delete(cancel))
        .route("/scheduled/{id}/send", post(send_now))
        .route("/follow-ups", get(follow_ups))
        .route("/follow-ups/{id}", axum::routing::delete(dismiss))
        .route("/follow-ups/{id}/snooze", post(snooze))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

async fn list(State(st): State<AppState>) -> ApiResult<Vec<ScheduledMessage>> {
    Ok(Json(st.service.scheduled_messages()?))
}

async fn create(
    State(st): State<AppState>,
    Path(account): Path<i64>,
    b: Result<Json<NewScheduled>, JsonRejection>,
) -> Result<(StatusCode, Json<ScheduledMessage>), ApiError> {
    let new = body(b)?;
    Ok((StatusCode::CREATED, Json(st.service.schedule_message(account, &new).await?)))
}

async fn one(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<ScheduledMessage> {
    Ok(Json(st.service.store().scheduled(id)?))
}

#[derive(Deserialize)]
struct NewTime {
    send_at: DateTime<Utc>,
}

async fn reschedule(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<NewTime>, JsonRejection>,
) -> ApiResult<ScheduledMessage> {
    let t = body(b)?;
    Ok(Json(st.service.reschedule(id, t.send_at)?))
}

/// Cancels and returns the message, in case it is to be edited again.
async fn cancel(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<OutgoingMessage> {
    Ok(Json(st.service.cancel_scheduled(id)?))
}

#[derive(Serialize)]
struct Outcome {
    sent: bool,
    message_id: Option<String>,
    saved_to_sent: bool,
    error: Option<String>,
    /// It failed and will not be retried any more.
    gave_up: bool,
}

async fn send_now(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Outcome> {
    let o = st.service.send_scheduled_now(id).await?;
    Ok(Json(match o.result {
        Ok(r) => Outcome {
            sent: true,
            message_id: r.message_id,
            saved_to_sent: r.saved_to_sent,
            error: None,
            gave_up: false,
        },
        Err(e) => Outcome {
            sent: false,
            message_id: None,
            saved_to_sent: false,
            error: Some(e),
            gave_up: o.gave_up,
        },
    }))
}

#[derive(Deserialize)]
struct FollowQuery {
    #[serde(default)]
    all: bool,
}

async fn follow_ups(
    State(st): State<AppState>,
    Query(q): Query<FollowQuery>,
) -> ApiResult<Vec<FollowUp>> {
    Ok(Json(st.service.follow_ups(!q.all)?))
}

async fn dismiss(State(st): State<AppState>, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    st.service.dismiss_follow_up(id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Snooze {
    days: u32,
}

async fn snooze(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<Snooze>, JsonRejection>,
) -> ApiResult<FollowUp> {
    let s = body(b)?;
    Ok(Json(st.service.snooze_follow_up(id, s.days)?))
}
