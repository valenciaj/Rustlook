// SPDX-License-Identifier: GPL-3.0-or-later
//! Rutas del filtro de correo no deseado.

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use rustlook_core::SpamTotals;
use serde::{Deserialize, Serialize};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/spam", get(stats).delete(reset))
        .route("/messages/{id}/spam", post(mark).get(score))
}

#[derive(Serialize)]
struct Stats {
    learned: SpamTotals,
    /// Ya ha aprendido bastante para apartar correo.
    ready: bool,
}

async fn stats(State(st): State<AppState>) -> Result<Json<Stats>, ApiError> {
    Ok(Json(Stats { learned: st.service.spam_stats()?, ready: st.service.spam_ready()? }))
}

async fn reset(State(st): State<AppState>) -> Result<StatusCode, ApiError> {
    st.service.spam_reset()?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Mark {
    is_spam: bool,
}

/// Aprende y mueve: a Correo no deseado, o de vuelta a la bandeja de entrada.
async fn mark(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<Mark>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(m) = b.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    st.service.mark_spam(id, m.is_spam).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct Score {
    /// De 0 (bueno) a 1 (spam).
    score: f64,
}

async fn score(State(st): State<AppState>, Path(id): Path<i64>) -> Result<Json<Score>, ApiError> {
    Ok(Json(Score { score: st.service.spam_score_of(id)? }))
}
