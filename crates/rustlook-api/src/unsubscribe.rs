// SPDX-License-Identifier: GPL-3.0-or-later
//! Routes to unsubscribe from newsletters.

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use rustlook_service::unsubscribe::Unsubscribe;

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/messages/{id}/unsubscribe", get(method).post(unsubscribe))
}

/// `null` if the message does not say how to unsubscribe.
async fn method(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Option<Unsubscribe>>, ApiError> {
    Ok(Json(st.service.unsubscribe_method(id)?))
}

async fn unsubscribe(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Unsubscribe>, ApiError> {
    Ok(Json(st.service.unsubscribe(id).await?))
}
