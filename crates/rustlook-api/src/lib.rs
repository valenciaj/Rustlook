// SPDX-License-Identifier: GPL-3.0-or-later
//! API REST de Rustlook. Contrato en `openapi/rustlook.yaml` (OpenAPI 3.2.0).
//!
//! - Modo local (por defecto): escucha solo en 127.0.0.1, sin token.
//! - Modo red: escucha en la IP configurada y exige `Authorization: Bearer <token>`
//!   en todas las rutas salvo `/health` y `/openapi.yaml`.

use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use rustlook_core::config::ApiConfig;
use rustlook_store::Store;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

pub const OPENAPI_YAML: &str = include_str!("../openapi/rustlook.yaml");

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Mutex<Store>>,
    pub require_token: bool,
}

/// Construye el router. `require_token` debe ser `config.requires_token()`.
pub fn router(state: AppState) -> Router {
    let v1 = Router::new()
        .route("/accounts", get(list_accounts))
        .route("/accounts/{id}", get(get_account))
        .route("/accounts/{id}/folders", get(list_folders))
        .route("/folders/{id}", get(get_folder))
        .route("/folders/{id}/messages", get(list_messages))
        .route("/messages/{id}", get(get_message))
        .route("/messages/{id}/body", get(get_body))
        .route("/search", get(search))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth));

    Router::new()
        .route("/health", get(|| async { Json(Health { status: "ok" }) }))
        .route(
            "/openapi.yaml",
            get(|| async { ([(header::CONTENT_TYPE, "application/yaml")], OPENAPI_YAML) }),
        )
        .nest("/v1", v1)
        .with_state(state)
}

/// Arranca el servidor con la configuración dada hasta que el futuro termine.
pub async fn serve(config: &ApiConfig, store: Arc<Mutex<Store>>) -> std::io::Result<()> {
    let addr = config.listen_addr();
    let state = AppState { store, require_token: config.requires_token() };
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, token = state.require_token, "API REST escuchando");
    axum::serve(listener, router(state)).await
}

async fn auth(State(st): State<AppState>, req: Request, next: Next) -> Response {
    if !st.require_token {
        return next.run(req).await;
    }
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let ok = match token {
        Some(t) => st.store.lock().unwrap().verify_api_token(t).unwrap_or(false),
        None => false,
    };
    if ok {
        next.run(req).await
    } else {
        ApiError(StatusCode::UNAUTHORIZED, "token no válido o ausente".into()).into_response()
    }
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(ErrorBody { error: self.1 })).into_response()
    }
}

impl From<rustlook_store::Error> for ApiError {
    fn from(e: rustlook_store::Error) -> Self {
        match e {
            rustlook_store::Error::NotFound => {
                ApiError(StatusCode::NOT_FOUND, "no encontrado".into())
            }
            other => {
                tracing::error!(error = %other, "error de almacenamiento");
                ApiError(StatusCode::INTERNAL_SERVER_ERROR, "error interno".into())
            }
        }
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

fn with_store<T>(
    st: &AppState,
    f: impl FnOnce(&Store) -> rustlook_store::Result<T>,
) -> ApiResult<T> {
    let store = st.store.lock().unwrap();
    Ok(Json(f(&store)?))
}

async fn list_accounts(State(st): State<AppState>) -> ApiResult<Vec<rustlook_core::Account>> {
    with_store(&st, |s| s.accounts())
}

async fn get_account(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<rustlook_core::Account> {
    with_store(&st, |s| s.account(id))
}

async fn list_folders(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Vec<rustlook_core::Folder>> {
    with_store(&st, |s| {
        s.account(id)?;
        s.folders(id)
    })
}

async fn get_folder(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<rustlook_core::Folder> {
    with_store(&st, |s| s.folder(id))
}

#[derive(Deserialize)]
struct Page {
    limit: Option<i64>,
    offset: Option<i64>,
}

const MAX_LIMIT: i64 = 500;

async fn list_messages(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(p): Query<Page>,
) -> ApiResult<Vec<rustlook_core::MessageSummary>> {
    let limit = p.limit.unwrap_or(50).clamp(1, MAX_LIMIT);
    let offset = p.offset.unwrap_or(0).max(0);
    with_store(&st, |s| {
        s.folder(id)?;
        s.messages(id, limit, offset)
    })
}

async fn get_message(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<rustlook_core::MessageSummary> {
    with_store(&st, |s| s.message(id))
}

async fn get_body(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<rustlook_core::MessageBody> {
    with_store(&st, |s| {
        s.message(id)?;
        s.message_body(id)?.ok_or(rustlook_store::Error::NotFound)
    })
}

#[derive(Deserialize)]
struct SearchParams {
    q: String,
    account_id: Option<i64>,
    limit: Option<i64>,
}

async fn search(
    State(st): State<AppState>,
    Query(p): Query<SearchParams>,
) -> ApiResult<Vec<rustlook_core::MessageSummary>> {
    let limit = p.limit.unwrap_or(50).clamp(1, MAX_LIMIT);
    with_store(&st, |s| s.search(&p.q, p.account_id, limit))
}

#[cfg(test)]
mod tests;
