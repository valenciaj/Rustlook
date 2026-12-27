// SPDX-License-Identifier: GPL-3.0-or-later
//! Routes for the signatures, text blocks and templates.

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get, put},
};
use rustlook_core::{Account, NewTemplate, NewTextBlock, Signature, Template, TextBlock};
use serde::Deserialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/accounts/{id}/signature", put(put_signature))
        .route("/accounts/{id}/signatures", get(list_signatures).put(put_signatures))
        .route("/text-blocks", get(list_blocks).post(save_block))
        .route("/text-blocks/{id}", put(update_block).delete(delete_block))
        .route("/templates", get(list_templates).post(save_template))
        .route("/templates/{id}", delete(delete_template))
}

fn read<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    let Json(b) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    Ok(b)
}

#[derive(Deserialize)]
struct SignatureBody {
    signature: Option<String>,
}

async fn put_signature(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<SignatureBody>, JsonRejection>,
) -> ApiResult<Account> {
    let b = read(body)?;
    with_store(&st, |s| {
        s.set_signature(id, b.signature.as_deref())?;
        s.account(id)
    })
}

async fn list_signatures(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Vec<Signature>> {
    with_store(&st, |s| s.signatures(id))
}

async fn put_signatures(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<Vec<Signature>>, JsonRejection>,
) -> ApiResult<Vec<Signature>> {
    let signatures = read(body)?;
    with_store(&st, |s| {
        s.set_signatures(id, &signatures)?;
        s.signatures(id)
    })
}

async fn list_blocks(State(st): State<AppState>) -> ApiResult<Vec<TextBlock>> {
    with_store(&st, |s| s.text_blocks())
}

async fn save_block(
    State(st): State<AppState>,
    body: Result<Json<NewTextBlock>, JsonRejection>,
) -> ApiResult<TextBlock> {
    let block = read(body)?;
    with_store(&st, |s| s.save_text_block(&block))
}

async fn update_block(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<NewTextBlock>, JsonRejection>,
) -> ApiResult<TextBlock> {
    let block = read(body)?;
    with_store(&st, |s| s.update_text_block(id, &block))
}

async fn delete_block(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_text_block(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_templates(State(st): State<AppState>) -> ApiResult<Vec<Template>> {
    with_store(&st, |s| s.templates())
}

async fn save_template(
    State(st): State<AppState>,
    body: Result<Json<NewTemplate>, JsonRejection>,
) -> ApiResult<Template> {
    let template = read(body)?;
    with_store(&st, |s| s.save_template(&template))
}

async fn delete_template(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_template(id)?;
    Ok(StatusCode::NO_CONTENT)
}
