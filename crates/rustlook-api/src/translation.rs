// SPDX-License-Identifier: GPL-3.0-or-later
//! Language of the messages and their translation.

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post, put},
};
use rustlook_service::translate::{Detected, Provider, Translation};
use serde::{Deserialize, Serialize};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/translation", get(status))
        .route("/translation/keys", put(set_keys))
        .route("/messages/{id}/language", get(language))
        .route("/messages/{id}/translation", post(translate))
}

#[derive(Serialize)]
struct Status {
    enabled: bool,
    model: String,
    has_jev_key: bool,
    has_openai_key: bool,
}

async fn status(State(st): State<AppState>) -> Result<Json<Status>, ApiError> {
    let c = st.service.settings().translation;
    Ok(Json(Status {
        enabled: c.enabled,
        model: c.model,
        has_jev_key: st.service.has_translation_key(Provider::Jev).await?,
        has_openai_key: st.service.has_translation_key(Provider::OpenAi).await?,
    }))
}

/// Those that are not sent stay as they are.
#[derive(Deserialize)]
struct Keys {
    jev: Option<String>,
    openai: Option<String>,
}

async fn set_keys(
    State(st): State<AppState>,
    b: Result<Json<Keys>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(keys) = b.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    for (provider, key) in [(Provider::Jev, keys.jev), (Provider::OpenAi, keys.openai)] {
        if let Some(key) = key {
            st.service.set_translation_key(provider, &key).await?;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `null` if it is turned off or there is nothing to tell it from.
async fn language(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Option<Detected>>, ApiError> {
    Ok(Json(st.service.message_language(id).await?))
}

#[derive(Deserialize)]
struct Options {
    model: Option<String>,
}

async fn translate(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(o): Query<Options>,
) -> Result<Json<Translation>, ApiError> {
    Ok(Json(st.service.translate_message(id, o.model.as_deref()).await?))
}
