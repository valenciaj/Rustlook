// SPDX-License-Identifier: GPL-3.0-or-later
//! Rutas de conversaciones (hilos).

use crate::{ApiResult, AppState, MAX_LIMIT, with_store};
use axum::{
    Router,
    extract::{Path, Query, State},
    routing::get,
};
use rustlook_core::{MessageSummary, Thread};
use serde::Deserialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/folders/{id}/threads", get(folder_threads))
        .route("/messages/{id}/thread", get(message_thread))
}

#[derive(Deserialize)]
struct ThreadsQuery {
    limit: Option<i64>,
    offset: Option<i64>,
    /// Por defecto, lo que diga la configuración.
    by_subject: Option<bool>,
}

/// Agrupa en hilos la página de mensajes de la carpeta.
async fn folder_threads(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<ThreadsQuery>,
) -> ApiResult<Vec<Thread>> {
    let limit = q.limit.unwrap_or(200).clamp(1, MAX_LIMIT);
    let offset = q.offset.unwrap_or(0).max(0);
    let by_subject = q.by_subject.unwrap_or_else(|| st.service.settings().threads.by_subject);
    with_store(&st, |s| {
        s.folder(id)?;
        Ok(rustlook_core::thread::group(s.messages(id, limit, offset)?, by_subject))
    })
}

#[derive(Deserialize)]
struct ThreadQuery {
    /// Buscar también en las demás carpetas de la cuenta (por defecto, la configuración).
    all_folders: Option<bool>,
}

async fn message_thread(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<ThreadQuery>,
) -> ApiResult<Vec<MessageSummary>> {
    let all = q.all_folders.unwrap_or_else(|| st.service.settings().threads.other_folders);
    with_store(&st, |s| s.thread_of(id, all))
}
