// SPDX-License-Identifier: GPL-3.0-or-later
//! What the composer needs: replies, forwards and drafts ready to edit, the addresses to send
//! from and the checks made before sending.

use crate::{ApiError, ApiResult, AppState};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rustlook_core::mailto::parse_mailto;
use rustlook_core::{Address, OutgoingMessage};
use rustlook_service::checks::{DictionaryInfo, Misspelling};
use serde::{Deserialize, Serialize};

const MAX_SUGGESTIONS: usize = 20;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/accounts/{id}/senders", get(senders))
        .route("/accounts/{id}/check-message", post(check_message))
        .route("/messages/{id}/reply", get(reply))
        .route("/messages/{id}/forward", get(forward))
        .route("/messages/{id}/draft", get(draft))
        .route("/messages/{id}/source", get(source))
        .route("/mailto", post(mailto))
        .route("/spelling/dictionaries", get(dictionaries))
        .route("/spelling/check", post(check_spelling))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

/// The account's address and its aliases.
async fn senders(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Vec<Address>> {
    Ok(Json(st.service.sender_addresses(id)?))
}

#[derive(Serialize)]
struct Checked {
    /// Word that mentions an attachment, if the message has none.
    forgotten_attachment: Option<String>,
    /// Recipients without a key, if the message is to be encrypted.
    missing_keys: Vec<String>,
}

async fn check_message(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<OutgoingMessage>, JsonRejection>,
) -> ApiResult<Checked> {
    let out = body(b)?;
    st.service.store().account(id)?;
    let missing_keys = if out.security.encrypt {
        let all: Vec<Address> = out.to.iter().chain(&out.cc).chain(&out.bcc).cloned().collect();
        st.service.missing_keys(out.security.method, &all)?
    } else {
        Vec::new()
    };
    Ok(Json(Checked { forgotten_attachment: st.service.forgotten_attachment(&out), missing_keys }))
}

#[derive(Serialize)]
struct Prepared {
    account_id: i64,
    message: OutgoingMessage,
}

#[derive(Serialize)]
struct PreparedReply {
    #[serde(flatten)]
    prepared: Prepared,
    /// `false`: the original could not be read, so its Reply-To is unknown.
    reply_to_checked: bool,
}

#[derive(Serialize)]
struct PreparedDraft {
    #[serde(flatten)]
    prepared: Prepared,
    /// To save or discard it.
    draft_id: Option<String>,
}

fn account_of(st: &AppState, message: i64) -> Result<i64, ApiError> {
    let store = st.service.store();
    Ok(store.folder(store.message(message)?.folder_id)?.account_id)
}

#[derive(Deserialize)]
struct ReplyQuery {
    #[serde(default)]
    all: bool,
    /// Also an HTML version, with the original's formatting.
    #[serde(default)]
    html: bool,
}

#[derive(Deserialize)]
struct ForwardQuery {
    #[serde(default)]
    html: bool,
}

async fn reply(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<ReplyQuery>,
) -> ApiResult<PreparedReply> {
    let account_id = account_of(&st, id)?;
    let text = match st.service.open_protected(id).await? {
        Some(o) => match o.protection.error {
            Some(e) => return Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, e)),
            None => o.text,
        },
        None => st.service.store().message_body(id)?.and_then(|b| b.text),
    };
    let r = st.service.prepare_reply(id, &text.unwrap_or_default(), q.all, q.html).await?;
    let mut message = r.message;
    // A reply goes out from the address the original was sent to.
    if let (None, Some(original)) = (&message.from, &message.in_reply_to) {
        message.from = st.service.reply_sender(account_id, original)?;
    }
    Ok(Json(PreparedReply {
        prepared: Prepared { account_id, message },
        reply_to_checked: r.reply_to_checked,
    }))
}

async fn forward(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<ForwardQuery>,
) -> ApiResult<Prepared> {
    let account_id = account_of(&st, id)?;
    Ok(Json(Prepared { account_id, message: st.service.prepare_forward(id, q.html).await? }))
}

async fn draft(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<PreparedDraft> {
    let account_id = account_of(&st, id)?;
    let (message, draft_id) = st.service.open_draft(id)?;
    Ok(Json(PreparedDraft { prepared: Prepared { account_id, message }, draft_id }))
}

async fn source(State(st): State<AppState>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    match st.service.message_source(id).await? {
        Some(raw) => Ok(([(header::CONTENT_TYPE, "message/rfc822")], raw).into_response()),
        None => Err(rustlook_store::Error::NotFound.into()),
    }
}

#[derive(Deserialize)]
struct Link {
    link: String,
}

/// The message that a `mailto:` link asks to write.
async fn mailto(b: Result<Json<Link>, JsonRejection>) -> ApiResult<OutgoingMessage> {
    parse_mailto(&body(b)?.link).map(Json).ok_or_else(|| {
        ApiError(StatusCode::UNPROCESSABLE_ENTITY, "it is not a mailto: link".into())
    })
}

async fn dictionaries(State(st): State<AppState>) -> Json<Vec<DictionaryInfo>> {
    Json(st.service.dictionaries())
}

#[derive(Deserialize)]
struct Text {
    text: String,
    /// Codes of the dictionaries (otherwise, those of the settings).
    languages: Option<Vec<String>>,
    max_suggestions: Option<usize>,
}

async fn check_spelling(
    State(st): State<AppState>,
    b: Result<Json<Text>, JsonRejection>,
) -> ApiResult<Vec<Misspelling>> {
    let t = body(b)?;
    let max = t.max_suggestions.unwrap_or(6).min(MAX_SUGGESTIONS);
    let service = st.service.clone();
    // Reading the dictionaries and looking for corrections take a while.
    let found = tokio::task::spawn_blocking(move || {
        service.check_spelling(&t.text, t.languages.as_deref(), max)
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(found?))
}

#[cfg(test)]
#[path = "compose_tests.rs"]
mod tests;
