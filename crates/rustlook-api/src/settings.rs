// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings (`config.toml`), access tokens and unread counts.

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get},
};
use rustlook_core::{FolderRole, config::Config};
use serde::Serialize;
use serde_json::Value;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/settings", get(read).patch(change))
        .route("/tokens", get(tokens))
        .route("/tokens/{id}", delete(revoke))
        .route("/unread", get(unread))
}

fn invalid(e: impl ToString) -> ApiError {
    ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string())
}

fn to_json(c: &Config) -> Value {
    serde_json::to_value(c).expect("the settings always serialise")
}

/// The settings as they are shown: without the OAuth client secrets.
pub(crate) fn visible(c: &Config) -> Value {
    let mut v = to_json(c);
    for provider in ["google", "microsoft"] {
        if let Some(app) = v["oauth"][provider].as_object_mut() {
            app.remove("client_secret");
        }
    }
    v
}

async fn read(State(st): State<AppState>) -> Json<Value> {
    Json(visible(&st.service.settings()))
}

/// JSON Merge Patch (RFC 7396): `null` removes, which here restores the default value.
fn merge(target: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Default::default());
    }
    let Some(target) = target.as_object_mut() else { return };
    for (key, value) in patch {
        if value.is_null() {
            target.remove(key);
        } else {
            merge(target.entry(key).or_insert(Value::Null), value);
        }
    }
}

/// First key of `patch` that is not a setting: it would be ignored without notice.
fn unknown(known: &Value, patch: &Value, path: &str) -> Option<String> {
    // Here the keys are commands, not settings.
    if path == "keyboard.shortcuts" {
        return None;
    }
    let (known, patch) = (known.as_object()?, patch.as_object()?);
    patch.iter().find_map(|(key, value)| {
        let path = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
        match known.get(key) {
            Some(k) => unknown(k, value, &path),
            None => Some(path),
        }
    })
}

fn patched(current: &Config, patch: &Value) -> Result<Config, String> {
    let mut v = to_json(current);
    if let Some(key) = unknown(&v, patch, "") {
        return Err(format!("unknown setting: {key}"));
    }
    merge(&mut v, patch);
    let new: Config = serde_json::from_value(v).map_err(|e| e.to_string())?;
    // Whoever has a token could open the API to the network or run any program.
    if new.api != current.api {
        return Err("`api` can only be changed on the computer running Rustlook".into());
    }
    if new.import.readpst != current.import.readpst {
        return Err("`import.readpst` can only be changed on the computer running Rustlook".into());
    }
    if new.device_sync != current.device_sync {
        return Err("`device_sync` can only be changed on the computer running Rustlook".into());
    }
    // It would write there a file with every password, although encrypted.
    if new.backup.folder != current.backup.folder {
        return Err("`backup.folder` can only be changed on the computer running Rustlook".into());
    }
    Ok(new)
}

async fn change(
    State(st): State<AppState>,
    b: Result<Json<Value>, JsonRejection>,
) -> ApiResult<Value> {
    let Json(patch) = b.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    if !patch.is_object() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "an object is expected".into()));
    }
    // First of all, so that a wrong patch is not taken for a broken file.
    patched(&st.service.settings(), &patch).map_err(invalid)?;
    let new = st
        .service
        .change_settings(|c| patched(c, &patch).map_err(rustlook_service::Error::Action))?;
    Ok(Json(visible(&new)))
}

#[derive(Serialize)]
pub(crate) struct Token {
    id: i64,
    name: String,
    created_at: String,
    last_used_at: Option<String>,
}

async fn tokens(State(st): State<AppState>) -> ApiResult<Vec<Token>> {
    with_store(&st, |s| {
        let all = s.api_tokens()?.into_iter().map(|t| Token {
            id: t.id,
            name: t.name,
            created_at: t.created_at,
            last_used_at: t.last_used_at,
        });
        Ok(all.collect())
    })
}

async fn revoke(State(st): State<AppState>, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    st.service.store().delete_api_token(id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct VirtualUnread {
    id: i64,
    unread: i64,
}

#[derive(Serialize)]
struct Unread {
    /// In the inboxes of every account.
    inbox: i64,
    /// Snoozed messages, read or not.
    snoozed: i64,
    virtual_folders: Vec<VirtualUnread>,
}

async fn unread(State(st): State<AppState>) -> ApiResult<Unread> {
    with_store(&st, |s| {
        let mut virtual_folders = Vec::new();
        for f in s.saved_searches()? {
            virtual_folders.push(VirtualUnread { id: f.id, unread: s.count_unread(&f.criteria)? });
        }
        Ok(Unread {
            inbox: s.unread_by_role(FolderRole::Inbox)?,
            snoozed: s.snoozed_count()?,
            virtual_folders,
        })
    })
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
