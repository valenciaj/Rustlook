// SPDX-License-Identifier: GPL-3.0-or-later
//! Routes for notes and their groups.

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, put},
};
use rustlook_core::{NewNote, NewNoteGroup, Note, NoteGroup};
use rustlook_store::NoteFilter;
use serde::Deserialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/notes", get(list_notes).post(add_note))
        .route("/notes/{id}", get(get_note).put(update_note).delete(delete_note))
        .route("/note-groups", get(list_groups).post(add_group))
        .route("/note-groups/{id}", put(rename_group).delete(delete_group))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

#[derive(Deserialize)]
struct NoteQuery {
    #[serde(default)]
    q: String,
    group_id: Option<i64>,
}

async fn list_notes(
    State(st): State<AppState>,
    Query(q): Query<NoteQuery>,
) -> ApiResult<Vec<Note>> {
    Ok(Json(st.service.notes(&NoteFilter { group_id: q.group_id, query: q.q })?))
}

async fn add_note(
    State(st): State<AppState>,
    b: Result<Json<NewNote>, JsonRejection>,
) -> Result<(StatusCode, Json<Note>), ApiError> {
    let note = st.service.add_note(body(b)?)?;
    Ok((StatusCode::CREATED, Json(note)))
}

async fn get_note(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Note> {
    with_store(&st, |s| s.note(id))
}

async fn update_note(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<NewNote>, JsonRejection>,
) -> ApiResult<Note> {
    let n = body(b)?;
    with_store(&st, |s| s.update_note(id, &n))
}

async fn delete_note(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_note(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_groups(State(st): State<AppState>) -> ApiResult<Vec<NoteGroup>> {
    with_store(&st, |s| s.note_groups())
}

async fn add_group(
    State(st): State<AppState>,
    b: Result<Json<NewNoteGroup>, JsonRejection>,
) -> Result<(StatusCode, Json<NoteGroup>), ApiError> {
    let g = body(b)?;
    let group = st.service.store().add_note_group(&g)?;
    Ok((StatusCode::CREATED, Json(group)))
}

async fn rename_group(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<NewNoteGroup>, JsonRejection>,
) -> ApiResult<NoteGroup> {
    let g = body(b)?;
    with_store(&st, |s| s.rename_note_group(id, &g))
}

async fn delete_group(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_note_group(id)?;
    Ok(StatusCode::NO_CONTENT)
}
