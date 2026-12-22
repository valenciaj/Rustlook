// SPDX-License-Identifier: GPL-3.0-or-later
//! Archive routes: archiving several messages and automatic archiving by date.

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::State,
    extract::rejection::JsonRejection,
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/archive", get(status))
        .route("/archive/run", post(run))
        .route("/messages/archive", post(archive_many))
}

#[derive(Serialize)]
struct Status {
    /// Automatic archiving is enabled (`[archive] auto`).
    auto: bool,
    older_than_days: u32,
    /// Messages it would archive now with the current settings.
    pending: usize,
}

async fn status(State(st): State<AppState>) -> Result<Json<Status>, ApiError> {
    let c = st.service.settings().archive;
    Ok(Json(Status {
        auto: c.auto,
        older_than_days: c.older_than_days,
        pending: st.service.auto_archive_pending()?,
    }))
}

#[derive(Deserialize, Default)]
struct Run {
    /// Only this account (otherwise, all of them).
    account_id: Option<i64>,
}

#[derive(Serialize)]
struct Archived {
    archived: usize,
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

/// Archives old mail now, even if automatic archiving is off.
async fn run(State(st): State<AppState>, b: Option<Json<Run>>) -> Result<Json<Archived>, ApiError> {
    let r = b.map(|Json(r)| r).unwrap_or_default();
    let archived = match r.account_id {
        Some(id) => st.service.auto_archive(id).await?,
        None => st.service.auto_archive_all().await?,
    };
    Ok(Json(Archived { archived }))
}

#[derive(Deserialize)]
struct Many {
    ids: Vec<i64>,
}

async fn archive_many(
    State(st): State<AppState>,
    b: Result<Json<Many>, JsonRejection>,
) -> Result<Json<Archived>, ApiError> {
    let m = body(b)?;
    Ok(Json(Archived { archived: st.service.archive_messages(&m.ids).await? }))
}
