// SPDX-License-Identifier: GPL-3.0-or-later
//! Phishing and forged sender warnings.

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use rustlook_core::PhishingReport;

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/messages/{id}/phishing", get(report))
}

/// `null` if there is nothing suspicious.
async fn report(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Option<PhishingReport>>, ApiError> {
    Ok(Json(st.service.phishing_report(id)?))
}
