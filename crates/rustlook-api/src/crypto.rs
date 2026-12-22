// SPDX-License-Identifier: GPL-3.0-or-later
//! Encryption and signing routes: keys, per-account settings and protected messages.

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use rustlook_core::{AccountCrypto, CryptoKey, CryptoMethod, OpenedMessage};
use serde::Deserialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/crypto/keys", get(list_keys))
        .route("/crypto/keys/generate", post(generate_key))
        .route("/crypto/keys/import", post(import_key))
        .route("/crypto/keys/{id}", get(get_key).delete(delete_key))
        .route("/accounts/{id}/crypto", get(get_account_crypto).put(put_account_crypto))
        .route("/messages/{id}/opened", get(opened_message))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

async fn list_keys(State(st): State<AppState>) -> ApiResult<Vec<CryptoKey>> {
    with_store(&st, |s| s.crypto_keys())
}

async fn get_key(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<CryptoKey> {
    with_store(&st, |s| s.crypto_key(id))
}

#[derive(Deserialize)]
struct Generate {
    method: CryptoMethod,
    #[serde(default)]
    name: String,
    email: String,
}

async fn generate_key(
    State(st): State<AppState>,
    b: Result<Json<Generate>, JsonRejection>,
) -> Result<(StatusCode, Json<CryptoKey>), ApiError> {
    let g = body(b)?;
    let k = match g.method {
        CryptoMethod::Pgp => st.service.generate_pgp_key(&g.name, &g.email).await?,
        CryptoMethod::Smime => st.service.generate_smime_cert(&g.name, &g.email).await?,
    };
    Ok((StatusCode::CREATED, Json(k)))
}

#[derive(Deserialize)]
struct Import {
    /// File in base64: OpenPGP (.asc), PEM certificate or PKCS#12.
    #[serde(with = "rustlook_core::base64_bytes")]
    data: Vec<u8>,
    #[serde(default)]
    password: String,
}

async fn import_key(
    State(st): State<AppState>,
    b: Result<Json<Import>, JsonRejection>,
) -> Result<(StatusCode, Json<CryptoKey>), ApiError> {
    let i = body(b)?;
    let k = st.service.import_crypto_key(&i.data, &i.password).await?;
    Ok((StatusCode::CREATED, Json(k)))
}

async fn delete_key(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.delete_crypto_key(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_account_crypto(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<AccountCrypto> {
    with_store(&st, |s| {
        s.account(id)?;
        s.account_crypto(id)
    })
}

async fn put_account_crypto(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<AccountCrypto>, JsonRejection>,
) -> ApiResult<AccountCrypto> {
    let mut c = body(b)?;
    c.account_id = id;
    with_store(&st, |s| {
        s.account(id)?;
        s.set_account_crypto(&c)?;
        s.account_crypto(id)
    })
}

/// The decrypted message and the signature status; `null` if it is not protected.
async fn opened_message(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Option<OpenedMessage>> {
    st.service.store().message(id)?;
    Ok(Json(st.service.open_protected(id).await?))
}
