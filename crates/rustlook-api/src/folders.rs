// SPDX-License-Identifier: GPL-3.0-or-later
//! Routes to manage folders: create, rename, delete and empty the Trash.

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, patch, post},
};
use rustlook_core::Folder;
use rustlook_service::folders::FolderDeletion;
use serde::{Deserialize, Serialize};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/accounts/{id}/folders", post(create))
        .route("/folders/{id}", patch(rename).delete(delete))
        .route("/folders/{id}/deletion", get(deletion))
        .route("/folders/{id}/empty", post(empty))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

#[derive(Deserialize)]
struct NewFolder {
    name: String,
    /// Folder in which it is created (otherwise, at the top level).
    parent_id: Option<i64>,
}

async fn create(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<NewFolder>, JsonRejection>,
) -> Result<(StatusCode, Json<Folder>), ApiError> {
    let f = body(b)?;
    let folder = st.service.create_folder(id, f.parent_id, &f.name).await?;
    Ok((StatusCode::CREATED, Json(folder)))
}

#[derive(Deserialize)]
struct Rename {
    name: String,
}

async fn rename(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<Rename>, JsonRejection>,
) -> Result<Json<Folder>, ApiError> {
    Ok(Json(st.service.rename_folder(id, &body(b)?.name).await?))
}

async fn delete(State(st): State<AppState>, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    st.service.delete_folder(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What deleting the folder would take with it, to ask before doing it.
async fn deletion(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<FolderDeletion>, ApiError> {
    Ok(Json(st.service.folder_deletion(id).await?))
}

#[derive(Serialize)]
struct Emptied {
    deleted: usize,
}

async fn empty(State(st): State<AppState>, Path(id): Path<i64>) -> Result<Json<Emptied>, ApiError> {
    Ok(Json(Emptied { deleted: st.service.empty_folder(id).await? }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, header};
    use rustlook_core::{FolderRole, NewAccount, Security, ServerConfig};
    use rustlook_service::Service;
    use std::sync::Arc;
    use tower::ServiceExt;

    /// What is rejected without connecting to the mail server.
    #[tokio::test]
    async fn rejected_requests() {
        let service =
            Service::in_memory(Arc::new(rustlook_secrets::MemorySecrets::default())).unwrap();
        let server = ServerConfig {
            host: "mail.example.com".into(),
            port: 993,
            security: Security::Tls,
            username: "ana".into(),
        };
        let inbox = {
            let s = service.store();
            let account = NewAccount {
                auth: Default::default(),
                display_name: "Ana".into(),
                email: "ana@example.com".into(),
                imap: server.clone(),
                smtp: server,
                jmap: None,
            };
            let a = s.create_account(&account).unwrap().id;
            s.upsert_folder(a, "INBOX", "INBOX", Some(FolderRole::Inbox)).unwrap()
        };
        let app = crate::router(AppState { service: Arc::new(service), require_token: false });
        let folder = format!("/v1/folders/{inbox}");
        let empty = format!("{folder}/empty");
        for (method, uri, body, expected) in [
            ("POST", "/v1/accounts/99/folders", r#"{"name":"x"}"#, StatusCode::NOT_FOUND),
            ("POST", "/v1/accounts/1/folders", "{}", StatusCode::BAD_REQUEST),
            ("PATCH", folder.as_str(), r#"{"name":"x"}"#, StatusCode::UNPROCESSABLE_ENTITY),
            ("DELETE", folder.as_str(), "", StatusCode::UNPROCESSABLE_ENTITY),
            ("DELETE", "/v1/folders/99", "", StatusCode::NOT_FOUND),
            ("POST", empty.as_str(), "", StatusCode::UNPROCESSABLE_ENTITY),
            ("GET", folder.as_str(), "", StatusCode::OK),
            ("GET", "/v1/accounts/1/folders", "", StatusCode::OK),
        ] {
            let req = Request::builder()
                .method(method)
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap();
            let status = app.clone().oneshot(req).await.unwrap().status();
            assert_eq!(status, expected, "{method} {uri}");
        }
    }
}
