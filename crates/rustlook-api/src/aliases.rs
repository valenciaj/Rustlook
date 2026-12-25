// SPDX-License-Identifier: GPL-3.0-or-later
//! Routes for the account aliases.

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use rustlook_core::Address;

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/accounts/{id}/aliases", get(list_aliases).put(put_aliases))
}

async fn list_aliases(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Vec<Address>> {
    with_store(&st, |s| s.aliases(id))
}

async fn put_aliases(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<Vec<Address>>, JsonRejection>,
) -> ApiResult<Vec<Address>> {
    let Json(aliases) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    with_store(&st, |s| {
        s.set_aliases(id, &aliases)?;
        s.aliases(id)
    })
}
