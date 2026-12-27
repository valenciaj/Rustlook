// SPDX-License-Identifier: GPL-3.0-or-later
//! Rustlook REST API. Contract in `openapi/rustlook.yaml` (OpenAPI 3.2.0).
//!
//! - Local mode (default): listens only on 127.0.0.1, without a token. Requests that a browser
//!   makes for a web page are rejected (see `local`).
//! - Network mode: listens on the configured IP and requires `Authorization: Bearer <token>`
//!   on every route except `/health` and `/openapi.yaml`.

use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use rustlook_core::{NewAccount, config::ApiConfig};
use rustlook_service::Service;
use rustlook_store::Store;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

mod aliases;
mod archive;
mod backup;
mod compose;
mod crypto;
mod export;
mod feeds;
mod folders;
mod import;
mod invitations;
mod labels;
mod local;
mod notes;
mod notifications;
mod oauth;
mod phishing;
mod pim;
mod receipts;
mod schedule;
mod settings;
mod snooze;
mod spam;
#[cfg(test)]
mod spec;
mod storage;
mod tasks;
mod threads;
mod unsubscribe;
mod webhooks;

pub const OPENAPI_YAML: &str = include_str!("../openapi/rustlook.yaml");

#[derive(Clone)]
pub struct AppState {
    pub service: Arc<Service>,
    pub require_token: bool,
}

/// Builds the router. `require_token` must be `config.requires_token()`.
pub fn router(state: AppState) -> Router {
    let v1 = Router::new()
        .route("/accounts", get(list_accounts).post(create_account))
        .route("/accounts/{id}", get(get_account).put(update_account).delete(delete_account))
        .route("/accounts/{id}/folders", get(list_folders))
        .route("/accounts/{id}/sync", axum::routing::post(sync_account))
        .route("/accounts/{id}/send", axum::routing::post(send_message))
        .route("/accounts/{id}/drafts", axum::routing::post(save_draft).delete(discard_draft))
        .route("/accounts/{id}/signature", axum::routing::put(put_signature))
        .route("/accounts/{id}/autoreply", get(get_autoreply).put(put_autoreply))
        .merge(notifications::routes())
        .route("/rules", get(list_rules).post(add_rule))
        .route("/rules/{id}", axum::routing::patch(patch_rule).delete(delete_rule))
        .route("/templates", get(list_templates).post(save_template))
        .route("/templates/{id}", axum::routing::delete(delete_template))
        .route("/unified/{role}/messages", get(unified_messages))
        .route("/folders/{id}", get(get_folder))
        .route("/folders/{id}/messages", get(list_messages))
        .route("/messages/{id}", get(get_message).delete(delete_message))
        .route("/messages/{id}/flags", axum::routing::patch(patch_flags))
        .route("/messages/{id}/move", axum::routing::post(move_message))
        .route("/messages/{id}/archive", axum::routing::post(archive_message))
        .route("/messages/{id}/body", get(get_body))
        .route("/messages/{id}/attachments", get(list_attachments))
        .route("/attachments/{id}", get(download_attachment))
        .route("/search", get(search))
        .merge(aliases::routes())
        .merge(compose::routes())
        .merge(oauth::routes())
        .merge(settings::routes())
        .merge(pim::routes())
        .merge(tasks::routes())
        .merge(notes::routes())
        .merge(crypto::routes())
        .merge(threads::routes())
        .merge(labels::routes())
        .merge(spam::routes())
        .merge(phishing::routes())
        .merge(storage::routes())
        .merge(archive::routes())
        .merge(export::routes())
        .merge(backup::routes())
        .merge(feeds::routes())
        .merge(folders::routes())
        .merge(import::routes())
        .merge(invitations::routes())
        .merge(schedule::routes())
        .merge(unsubscribe::routes())
        .merge(receipts::routes())
        .merge(snooze::routes())
        .merge(webhooks::routes())
        .route_layer(middleware::from_fn_with_state(state.clone(), auth));

    let app = Router::new()
        .route(
            "/health",
            get(|| async { Json(Health { status: "ok", version: env!("CARGO_PKG_VERSION") }) }),
        )
        .route(
            "/openapi.yaml",
            get(|| async { ([(header::CONTENT_TYPE, "application/yaml")], OPENAPI_YAML) }),
        )
        .nest("/v1", v1)
        .with_state(state)
        .layer(middleware::from_fn(json_errors));
    #[cfg(test)]
    let app = app.layer(middleware::from_fn(spec::compare));
    app
}

/// Gives the errors that axum answers on its own (unknown path or method, a parameter that
/// cannot be read, a body that is too big) the same format as the rest.
async fn json_errors(req: Request, next: Next) -> Response {
    let res = next.run(req).await;
    let status = res.status();
    let json = res
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|t| t.as_bytes().starts_with(b"application/json"));
    if json || !(status.is_client_error() || status.is_server_error()) {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let text = axum::body::to_bytes(body, 64 * 1024).await.unwrap_or_default();
    let error = match String::from_utf8_lossy(&text).trim() {
        "" => status.canonical_reason().unwrap_or("error").to_lowercase(),
        t => t.to_string(),
    };
    // The rest of the headers stay: `Allow` says which methods there are.
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.remove(header::CONTENT_TYPE);
    (parts, Json(ErrorBody { error })).into_response()
}

/// Starts the server with the given configuration until the future ends.
pub async fn serve(config: &ApiConfig, service: Arc<Service>) -> std::io::Result<()> {
    let addr = config.listen_addr();
    let state = AppState { service, require_token: config.requires_token() };
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, token = state.require_token, "REST API listening");
    axum::serve(listener, router(state)).await
}

/// Token a request comes with, if it is valid. Without one it is `None`, in local mode.
#[derive(Clone, Copy)]
pub(crate) struct TokenId(pub Option<i64>);

async fn auth(State(st): State<AppState>, mut req: Request, next: Next) -> Response {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let id = token.and_then(|t| st.service.store().verify_api_token(t).unwrap_or(None));
    req.extensions_mut().insert(TokenId(id));
    if id.is_some() || (!st.require_token && local::is_local(req.uri(), req.headers())) {
        next.run(req).await
    } else if !st.require_token {
        let error = "without a token, only programs on this computer can use the API";
        ApiError(StatusCode::FORBIDDEN, error.into()).into_response()
    } else {
        ApiError(StatusCode::UNAUTHORIZED, "invalid or missing token".into()).into_response()
    }
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    version: &'static str,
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
            rustlook_store::Error::NotFound => ApiError(StatusCode::NOT_FOUND, "not found".into()),
            rustlook_store::Error::Conflict(m) => ApiError(StatusCode::CONFLICT, m),
            rustlook_store::Error::Invalid(m) => ApiError(StatusCode::UNPROCESSABLE_ENTITY, m),
            other => {
                tracing::error!(error = %other, "storage error");
                ApiError(StatusCode::INTERNAL_SERVER_ERROR, "internal error".into())
            }
        }
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

fn with_store<T>(
    st: &AppState,
    f: impl FnOnce(&Store) -> rustlook_store::Result<T>,
) -> ApiResult<T> {
    let store = st.service.store();
    Ok(Json(f(&store)?))
}

impl From<rustlook_service::Error> for ApiError {
    fn from(e: rustlook_service::Error) -> Self {
        use rustlook_service::Error as E;
        match e {
            E::Store(e) => e.into(),
            E::Invalid(e) => ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()),
            E::Action(m) => ApiError(StatusCode::UNPROCESSABLE_ENTITY, m),
            E::Import(e) => ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()),
            E::Mail(e) => ApiError(StatusCode::BAD_GATEWAY, e.to_string()),
            // The OAuth provider failed or it must be authorised again from the app.
            e @ (E::OAuth(_) | E::ReauthRequired(_) | E::Dav(_) | E::Storage(_) | E::Crypto(_)) => {
                ApiError(StatusCode::BAD_GATEWAY, e.to_string())
            }
            other => {
                tracing::error!(error = %other, "service error");
                ApiError(StatusCode::INTERNAL_SERVER_ERROR, "internal error".into())
            }
        }
    }
}

#[derive(Deserialize)]
struct CreateAccount {
    #[serde(flatten)]
    account: NewAccount,
    password: String,
}

#[derive(Deserialize)]
struct UpdateAccount {
    #[serde(flatten)]
    account: NewAccount,
    password: Option<String>,
}

async fn update_account(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<UpdateAccount>, JsonRejection>,
) -> Result<Json<rustlook_core::Account>, ApiError> {
    let Json(req) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let account = st.service.update_account(id, &req.account, req.password.as_deref()).await?;
    Ok(Json(account))
}

async fn create_account(
    State(st): State<AppState>,
    body: Result<Json<CreateAccount>, JsonRejection>,
) -> Result<(StatusCode, Json<rustlook_core::Account>), ApiError> {
    let Json(req) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let account = st.service.add_account(&req.account, &req.password).await?;
    Ok((StatusCode::CREATED, Json(account)))
}

#[derive(Serialize)]
struct SyncResult {
    folders: usize,
    new_messages: usize,
    updated_flags: usize,
    deleted: usize,
    archived: usize,
}

async fn sync_account(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<SyncResult>, ApiError> {
    let r = st.service.sync_account(id).await?;
    Ok(Json(SyncResult {
        folders: r.folders,
        new_messages: r.new_messages,
        updated_flags: r.updated_flags,
        deleted: r.deleted,
        archived: r.archived,
    }))
}

#[derive(Serialize)]
struct SendResult {
    message_id: Option<String>,
    saved_to_sent: bool,
}

#[derive(Deserialize)]
struct SendQuery {
    /// Remind after N days if nobody replies.
    follow_up_days: Option<u32>,
}

async fn send_message(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<SendQuery>,
    body: Result<Json<rustlook_core::OutgoingMessage>, JsonRejection>,
) -> Result<Json<SendResult>, ApiError> {
    let Json(out) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let r = st.service.send_tracked(id, &out, q.follow_up_days).await?;
    Ok(Json(SendResult { message_id: r.message_id, saved_to_sent: r.saved_to_sent }))
}

#[derive(Deserialize)]
struct DraftRequest {
    draft_id: Option<String>,
    message: rustlook_core::OutgoingMessage,
}

#[derive(Serialize, Deserialize)]
struct DraftRef {
    draft_id: String,
}

async fn save_draft(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<DraftRequest>, JsonRejection>,
) -> Result<Json<DraftRef>, ApiError> {
    let Json(req) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let draft_id = st.service.save_draft(id, &req.message, req.draft_id.as_deref()).await?;
    Ok(Json(DraftRef { draft_id }))
}

async fn discard_draft(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<DraftRef>,
) -> Result<StatusCode, ApiError> {
    st.service.discard_draft(id, &q.draft_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_account(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.remove_account(id).await?;
    Ok(StatusCode::NO_CONTENT)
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

pub(crate) const MAX_LIMIT: i64 = 500;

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

#[derive(Deserialize)]
struct SignatureBody {
    signature: Option<String>,
}

async fn put_signature(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<SignatureBody>, JsonRejection>,
) -> ApiResult<rustlook_core::Account> {
    let Json(b) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    with_store(&st, |s| {
        s.set_signature(id, b.signature.as_deref())?;
        s.account(id)
    })
}

async fn get_autoreply(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<rustlook_core::AutoReply> {
    with_store(&st, |s| s.autoreply(id))
}

async fn put_autoreply(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<rustlook_core::AutoReply>, JsonRejection>,
) -> ApiResult<rustlook_core::AutoReply> {
    let Json(a) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    // On Google and Microsoft accounts it is also applied on the server.
    st.service.set_autoreply(id, &a).await?;
    with_store(&st, |s| s.autoreply(id))
}

async fn list_rules(State(st): State<AppState>) -> ApiResult<Vec<rustlook_core::Rule>> {
    with_store(&st, |s| s.rules())
}

async fn add_rule(
    State(st): State<AppState>,
    body: Result<Json<rustlook_core::NewRule>, JsonRejection>,
) -> Result<(StatusCode, Json<rustlook_core::Rule>), ApiError> {
    let Json(r) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let rule = st.service.store().add_rule(&r)?;
    Ok((StatusCode::CREATED, Json(rule)))
}

#[derive(Deserialize)]
struct RulePatch {
    enabled: bool,
}

async fn patch_rule(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<RulePatch>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(p) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    st.service.store().set_rule_enabled(id, p.enabled)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_rule(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_rule(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_templates(State(st): State<AppState>) -> ApiResult<Vec<rustlook_core::Template>> {
    with_store(&st, |s| s.templates())
}

#[derive(Deserialize)]
struct NewTemplate {
    name: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    body: String,
}

async fn save_template(
    State(st): State<AppState>,
    body: Result<Json<NewTemplate>, JsonRejection>,
) -> ApiResult<rustlook_core::Template> {
    let Json(t) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    with_store(&st, |s| s.save_template(&t.name, &t.subject, &t.body))
}

async fn delete_template(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_template(id)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Unified inbox: messages of the folders with that role in every account.
async fn unified_messages(
    State(st): State<AppState>,
    Path(role): Path<String>,
    Query(p): Query<Page>,
) -> Result<Json<Vec<rustlook_core::MessageSummary>>, ApiError> {
    let role = rustlook_core::FolderRole::parse(&role)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("unknown role: {role}")))?;
    let limit = p.limit.unwrap_or(50).clamp(1, MAX_LIMIT);
    let offset = p.offset.unwrap_or(0).max(0);
    with_store(&st, |s| s.messages_by_role(role, limit, offset))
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

async fn list_attachments(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Vec<rustlook_core::Attachment>> {
    with_store(&st, |s| {
        s.message(id)?;
        s.attachments(id)
    })
}

async fn download_attachment(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let (a, data) = st.service.attachment_content(id).await?;
    let name = a.filename.unwrap_or_else(|| format!("attachment-{id}"));
    // Safe name for the header: no quotes or line breaks.
    let safe: String =
        name.chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\').collect();
    let ascii: String = safe.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
    let encoded: String = safe
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    let disposition = format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}");
    let ct = if a.content_type.contains(['\r', '\n']) {
        "application/octet-stream".to_string()
    } else {
        a.content_type
    };
    Ok(([(header::CONTENT_TYPE, ct), (header::CONTENT_DISPOSITION, disposition)], data)
        .into_response())
}

#[derive(Deserialize)]
struct FlagsPatch {
    seen: Option<bool>,
    flagged: Option<bool>,
    answered: Option<bool>,
}

async fn patch_flags(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<FlagsPatch>, JsonRejection>,
) -> Result<Json<rustlook_core::MessageSummary>, ApiError> {
    let Json(p) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let current = st.service.store().message(id)?.flags;
    let flags = rustlook_core::Flags {
        seen: p.seen.unwrap_or(current.seen),
        flagged: p.flagged.unwrap_or(current.flagged),
        answered: p.answered.unwrap_or(current.answered),
        draft: current.draft,
    };
    st.service.set_message_flags(id, flags).await?;
    Ok(Json(st.service.store().message(id)?))
}

#[derive(Deserialize)]
struct MoveTo {
    folder_id: i64,
}

async fn move_message(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Result<Json<MoveTo>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(m) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    st.service.move_message(id, m.folder_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn archive_message(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.archive_message(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_message(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.delete_message(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SearchParams {
    q: Option<String>,
    #[serde(default)]
    sender: String,
    #[serde(default)]
    recipient: String,
    date_from: Option<chrono::NaiveDate>,
    date_to: Option<chrono::NaiveDate>,
    newer_than_days: Option<u32>,
    #[serde(default)]
    attachments_only: bool,
    min_size: Option<i64>,
    max_size: Option<i64>,
    label_id: Option<i64>,
    account_id: Option<i64>,
    #[serde(default)]
    unread_only: bool,
    #[serde(default)]
    flagged_only: bool,
    include_trash: Option<bool>,
    limit: Option<i64>,
}

async fn search(
    State(st): State<AppState>,
    Query(p): Query<SearchParams>,
) -> ApiResult<Vec<rustlook_core::MessageSummary>> {
    let limit = p.limit.unwrap_or(50).clamp(1, MAX_LIMIT);
    let c = rustlook_core::SearchCriteria {
        query: p.q.clone().unwrap_or_default(),
        account_id: p.account_id,
        label_id: p.label_id,
        unread_only: p.unread_only,
        flagged_only: p.flagged_only,
        attachments_only: p.attachments_only,
        newer_than_days: p.newer_than_days,
        include_trash: p.include_trash.unwrap_or(true),
        sender: p.sender,
        recipient: p.recipient,
        date_from: p.date_from,
        date_to: p.date_to,
        min_size: p.min_size,
        max_size: p.max_size,
    };
    // Without anything to look for it would be the whole mailbox.
    if c == (rustlook_core::SearchCriteria { include_trash: c.include_trash, ..Default::default() })
    {
        return match p.q {
            Some(_) => Ok(Json(Vec::new())),
            None => {
                let text = "give some text or a filter to search for";
                Err(ApiError(StatusCode::BAD_REQUEST, text.into()))
            }
        };
    }
    with_store(&st, |s| s.search_with(&c, limit))
}

#[cfg(test)]
mod server_tests;
#[cfg(test)]
mod tests;
