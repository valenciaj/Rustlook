// SPDX-License-Identifier: GPL-3.0-or-later
//! S3 storage routes: status, upload of attachments and files shared with a link.

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    routing::{get, post, put},
};
use rustlook_core::config::StorageConfig;
use rustlook_core::{AttachmentData, SharedFile};
use rustlook_service::storage::StorageReport;
use rustlook_service::storage_move::MoveReport;
use serde::{Deserialize, Serialize};

/// Files sent in the request, in base64.
const MAX_BODY: usize = 256 * 1024 * 1024;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/storage", get(status))
        .route("/storage/sync", post(sync))
        .route("/storage/restore", post(restore))
        .route("/storage/move", post(move_to))
        .route("/storage/secret", put(set_secret))
        .route("/storage/test", post(test))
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
    encrypt_attachments: bool,
    /// The secret key is in the keyring.
    has_secret: bool,
    /// Attachments that are only in the bucket, and their size in bytes.
    only_in_bucket: i64,
    only_in_bucket_bytes: i64,
}

async fn status(State(st): State<AppState>) -> Result<Json<Status>, ApiError> {
    let c = st.service.settings().storage;
    let (only_in_bucket, only_in_bucket_bytes) = st.service.store().only_remote_totals()?;
    Ok(Json(Status {
        only_in_bucket,
        only_in_bucket_bytes,
        enabled: c.enabled,
        endpoint: c.endpoint,
        bucket: c.bucket,
        store_attachments: c.store_attachments,
        keep_local: c.keep_local,
        encrypt_attachments: c.encrypt_attachments,
        has_secret: st.service.has_storage_secret().await?,
    }))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

#[derive(Deserialize)]
struct Secret {
    secret: String,
}

async fn set_secret(
    State(st): State<AppState>,
    b: Result<Json<Secret>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    st.service.set_storage_secret(body(b)?.secret.trim()).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Test {
    /// Settings to try (otherwise, the saved ones).
    storage: Option<StorageConfig>,
    /// Secret key to try (otherwise, the one in the keyring).
    secret: Option<String>,
}

/// Uploads, reads and deletes a small file.
async fn test(
    State(st): State<AppState>,
    b: Result<Json<Test>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let t = body(b)?;
    let c = t.storage.unwrap_or_else(|| st.service.settings().storage);
    st.service.test_storage(&c, t.secret.as_deref()).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn sync(State(st): State<AppState>) -> Result<Json<StorageReport>, ApiError> {
    Ok(Json(st.service.sync_storage().await?))
}

/// Runs until the end even if the client leaves: it must not stop halfway through a change.
async fn to_the_end<F>(work: F) -> Result<Json<MoveReport>, ApiError>
where
    F: Future<Output = rustlook_service::Result<MoveReport>> + Send + 'static,
{
    let done = tokio::spawn(work).await;
    Ok(Json(done.map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??))
}

async fn restore(State(st): State<AppState>) -> Result<Json<MoveReport>, ApiError> {
    to_the_end(async move { st.service.restore_attachments(&|_, _| ()).await }).await
}

#[derive(Deserialize)]
struct Move {
    /// Settings with the new bucket.
    storage: StorageConfig,
    /// Its secret key (otherwise, the one in the keyring).
    secret: Option<String>,
}

async fn move_to(
    State(st): State<AppState>,
    b: Result<Json<Move>, JsonRejection>,
) -> Result<Json<MoveReport>, ApiError> {
    let m = body(b)?;
    to_the_end(
        async move { st.service.move_storage(&m.storage, m.secret.as_deref(), &|_, _| ()).await },
    )
    .await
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
