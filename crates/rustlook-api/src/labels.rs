// SPDX-License-Identifier: GPL-3.0-or-later
//! Rutas de etiquetas y carpetas virtuales (búsquedas guardadas).

use crate::{ApiError, ApiResult, AppState, MAX_LIMIT, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, put},
};
use rustlook_core::{Label, MessageSummary, NewLabel, NewSavedSearch, SavedSearch};
use serde::Deserialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/labels", get(list_labels).post(add_label))
        .route("/labels/{id}", put(update_label).delete(delete_label))
        .route("/labels/{id}/messages", get(label_messages))
        .route("/messages/{id}/labels", put(set_message_labels))
        .route("/virtual-folders", get(list_folders).post(add_folder))
        .route("/virtual-folders/{id}", get(get_folder).put(update_folder).delete(delete_folder))
        .route("/virtual-folders/{id}/messages", get(folder_messages))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

#[derive(Deserialize)]
struct Limit {
    limit: Option<i64>,
}

impl Limit {
    fn get(&self) -> i64 {
        self.limit.unwrap_or(50).clamp(1, MAX_LIMIT)
    }
}

async fn list_labels(State(st): State<AppState>) -> ApiResult<Vec<Label>> {
    with_store(&st, |s| s.labels())
}

async fn add_label(
    State(st): State<AppState>,
    b: Result<Json<NewLabel>, JsonRejection>,
) -> Result<(StatusCode, Json<Label>), ApiError> {
    let l = body(b)?;
    let created = st.service.store().add_label(&l)?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_label(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<NewLabel>, JsonRejection>,
) -> ApiResult<Label> {
    let l = body(b)?;
    with_store(&st, |s| s.update_label(id, &l))
}

async fn delete_label(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_label(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn label_messages(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<Limit>,
) -> ApiResult<Vec<MessageSummary>> {
    with_store(&st, |s| {
        s.label(id)?;
        s.messages_with_label(id, q.get())
    })
}

#[derive(Deserialize)]
struct MessageLabels {
    labels: Vec<i64>,
}

async fn set_message_labels(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<MessageLabels>, JsonRejection>,
) -> ApiResult<MessageSummary> {
    let req = body(b)?;
    st.service.set_message_labels(id, &req.labels).await?;
    with_store(&st, |s| s.message(id))
}

async fn list_folders(State(st): State<AppState>) -> ApiResult<Vec<SavedSearch>> {
    with_store(&st, |s| s.saved_searches())
}

async fn get_folder(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<SavedSearch> {
    with_store(&st, |s| s.saved_search(id))
}

async fn add_folder(
    State(st): State<AppState>,
    b: Result<Json<NewSavedSearch>, JsonRejection>,
) -> Result<(StatusCode, Json<SavedSearch>), ApiError> {
    let f = body(b)?;
    let created = st.service.store().add_saved_search(&f)?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_folder(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<NewSavedSearch>, JsonRejection>,
) -> ApiResult<SavedSearch> {
    let f = body(b)?;
    with_store(&st, |s| s.update_saved_search(id, &f))
}

async fn delete_folder(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_saved_search(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn folder_messages(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<Limit>,
) -> ApiResult<Vec<MessageSummary>> {
    with_store(&st, |s| {
        let f = s.saved_search(id)?;
        s.find_messages(&f.criteria, q.get())
    })
}
