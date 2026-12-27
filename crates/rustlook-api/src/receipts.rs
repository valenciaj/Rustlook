// SPDX-License-Identifier: GPL-3.0-or-later
//! Read receipt routes.

use crate::{ApiError, ApiResult, AppState};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use rustlook_core::Receipts;
use serde::Deserialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/messages/{id}/receipts", get(receipts).post(answer))
}

async fn receipts(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Receipts> {
    Ok(Json(st.service.receipts(id)?))
}

#[derive(Deserialize)]
struct Answer {
    send: bool,
}

async fn answer(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<Answer>, JsonRejection>,
) -> ApiResult<Receipts> {
    let Json(b) = b.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    Ok(Json(st.service.answer_receipt(id, b.send).await?))
}
