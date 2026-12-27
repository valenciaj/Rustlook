// SPDX-License-Identifier: GPL-3.0-or-later
//! Task routes (VTODO).

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, patch},
};
use rustlook_core::{NewTask, Task, TaskList, TaskStatus};
use serde::Deserialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/tasks", get(list_tasks).post(add_task))
        .route("/tasks/{id}", get(get_task).put(update_task).delete(delete_task))
        .route("/tasks/{id}/status", patch(set_status))
        .route("/task-lists", get(list_lists).post(add_list))
        .route("/task-lists/{id}", get(get_list).patch(rename_list).delete(delete_list))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

#[derive(Deserialize)]
struct TaskQuery {
    calendar_id: Option<i64>,
    /// If not given: whatever the configuration says (`tasks.show_completed`).
    include_closed: Option<bool>,
    label: Option<String>,
}

async fn list_tasks(
    State(st): State<AppState>,
    Query(q): Query<TaskQuery>,
) -> ApiResult<Vec<Task>> {
    let mut tasks = st.service.tasks(q.calendar_id, q.include_closed)?;
    if let Some(l) = q.label {
        tasks.retain(|t| t.task.has_label(&l));
    }
    Ok(Json(tasks))
}

async fn add_task(
    State(st): State<AppState>,
    b: Result<Json<NewTask>, JsonRejection>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let t = body(b)?;
    let task = st.service.store().add_task(&t)?;
    Ok((StatusCode::CREATED, Json(task)))
}

async fn get_task(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Task> {
    with_store(&st, |s| s.task(id))
}

async fn update_task(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<NewTask>, JsonRejection>,
) -> ApiResult<Task> {
    let t = body(b)?;
    with_store(&st, |s| s.update_task(id, &t))
}

#[derive(Deserialize)]
struct StatusBody {
    status: TaskStatus,
}

async fn set_status(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<StatusBody>, JsonRejection>,
) -> ApiResult<Task> {
    let s = body(b)?;
    with_store(&st, |store| store.set_task_status(id, s.status))
}

async fn delete_task(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_task(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_lists(State(st): State<AppState>) -> ApiResult<Vec<TaskList>> {
    Ok(Json(st.service.task_lists()?))
}

async fn get_list(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<TaskList> {
    with_store(&st, |s| s.task_list(id))
}

#[derive(Deserialize)]
struct NewList {
    name: String,
    /// CalDAV account in which it is created (otherwise, on this computer).
    dav_account_id: Option<i64>,
}

async fn add_list(
    State(st): State<AppState>,
    b: Result<Json<NewList>, JsonRejection>,
) -> Result<(StatusCode, Json<TaskList>), ApiError> {
    let l = body(b)?;
    let list = st.service.create_task_list(&l.name, l.dav_account_id).await?;
    Ok((StatusCode::CREATED, Json(list)))
}

#[derive(Deserialize)]
struct RenameList {
    name: String,
}

async fn rename_list(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<RenameList>, JsonRejection>,
) -> ApiResult<TaskList> {
    Ok(Json(st.service.rename_task_list(id, &body(b)?.name).await?))
}

async fn delete_list(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.delete_task_list(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
