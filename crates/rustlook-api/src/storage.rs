// SPDX-License-Identifier: GPL-3.0-or-later
//! S3 storage routes: status, upload of attachments and files shared with a link.

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    routing::{get, post},
};
use rustlook_core::{AttachmentData, SharedFile};
use rustlook_service::storage::StorageReport;
use serde::Serialize;

/// Files sent in the request, in base64.
const MAX_BODY: usize = 256 * 1024 * 1024;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/storage", get(status))
        .route("/storage/sync", post(sync))
        .route("/shared-files", get(list).post(share).layer(DefaultBodyLimit::max(MAX_BODY)))
        .route("/shared-files/{id}", get(one).delete(remove))
        .route("/shared-files/{id}/link", post(renew))
}

#[derive(Serialize)]
struct Status {
    enabled: bool,
    endpoint: String,
    bucket: String,
    store_attachments: bool,
    keep_local: bool,
}

async fn status(State(st): State<AppState>) -> Json<Status> {
    let c = st.service.settings().storage;
    Json(Status {
        enabled: c.enabled,
        endpoint: c.endpoint,
        bucket: c.bucket,
        store_attachments: c.store_attachments,
        keep_local: c.keep_local,
    })
}

async fn sync(State(st): State<AppState>) -> Result<Json<StorageReport>, ApiError> {
    Ok(Json(st.service.sync_storage().await?))
}

async fn list(State(st): State<AppState>) -> Result<Json<Vec<SharedFile>>, ApiError> {
    Ok(Json(st.service.store().shared_files()?))
}

async fn share(
    State(st): State<AppState>,
    b: Result<Json<AttachmentData>, JsonRejection>,
) -> Result<(StatusCode, Json<SharedFile>), ApiError> {
    let Json(file) = b.map_err(|e| {
        let status = match e.status() {
            StatusCode::PAYLOAD_TOO_LARGE => StatusCode::PAYLOAD_TOO_LARGE,
            _ => StatusCode::BAD_REQUEST,
        };
        ApiError(status, e.body_text())
    })?;
    Ok((StatusCode::CREATED, Json(st.service.share_data(file).await?)))
}

async fn one(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<SharedFile>, ApiError> {
    Ok(Json(st.service.store().shared_file(id)?))
}

async fn renew(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<SharedFile>, ApiError> {
    Ok(Json(st.service.renew_link(id).await?))
}

async fn remove(State(st): State<AppState>, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    st.service.delete_shared_file(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
