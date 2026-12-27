// SPDX-License-Identifier: GPL-3.0-or-later
//! Route for exporting mail to files (mbox or .eml) on the computer running Rustlook.

use crate::{ApiError, AppState};
use axum::{
    Json, Router, extract::State, extract::rejection::JsonRejection, http::StatusCode,
    routing::post,
};
use rustlook_service::export::{ExportFormat, ExportReport, ExportSource};
use serde::Deserialize;
use std::path::PathBuf;

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/export", post(export))
}

#[derive(Deserialize)]
struct Export {
    format: ExportFormat,
    path: PathBuf,
    account_id: Option<i64>,
    folder_id: Option<i64>,
    #[serde(default)]
    subfolders: bool,
    ids: Option<Vec<i64>>,
}

async fn export(
    State(st): State<AppState>,
    b: Result<Json<Export>, JsonRejection>,
) -> Result<Json<ExportReport>, ApiError> {
    let Json(e) = b.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let source = match (e.account_id, e.folder_id, e.ids) {
        (Some(id), None, None) => ExportSource::Account(id),
        (None, Some(id), None) => ExportSource::Folder { id, subfolders: e.subfolders },
        (None, None, Some(ids)) => ExportSource::Messages(ids),
        _ => {
            let text = "give one of account_id, folder_id or ids";
            return Err(ApiError(StatusCode::BAD_REQUEST, text.into()));
        }
    };
    Ok(Json(st.service.export_mail(&source, e.format, &e.path, &|_| true).await?))
}
