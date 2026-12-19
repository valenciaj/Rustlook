// SPDX-License-Identifier: GPL-3.0-or-later
//! Rutas de tareas (VTODO).

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, patch},
};
use rustlook_core::{NewTask, Task, TaskStatus};
use serde::Deserialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/tasks", get(list_tasks).post(add_task))
        .route("/tasks/{id}", get(get_task).put(update_task).delete(delete_task))
        .route("/tasks/{id}/status", patch(set_status))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

#[derive(Deserialize)]
struct TaskQuery {
    calendar_id: Option<i64>,
    /// Sin indicar: lo que diga la configuración (`tasks.show_completed`).
    include_closed: Option<bool>,
}

async fn list_tasks(
    State(st): State<AppState>,
    Query(q): Query<TaskQuery>,
) -> ApiResult<Vec<Task>> {
    Ok(Json(st.service.tasks(q.calendar_id, q.include_closed)?))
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
