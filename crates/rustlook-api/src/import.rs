// SPDX-License-Identifier: GPL-3.0-or-later
//! Rutas para importar correo (mbox, Thunderbird, PST). Las rutas son de
//! ficheros del equipo donde corre Rustlook.

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::State,
    extract::rejection::JsonRejection,
    http::StatusCode,
    routing::{get, post},
};
use rustlook_service::import::{ImportReport, PlannedFolder, SourceKind};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/import", post(import))
        .route("/import/plan", post(plan))
        .route("/import/thunderbird-profiles", get(profiles))
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Mbox,
    Thunderbird,
    Pst,
}

impl From<Kind> for SourceKind {
    fn from(k: Kind) -> Self {
        match k {
            Kind::Mbox => SourceKind::Mbox,
            Kind::Thunderbird => SourceKind::Thunderbird,
            Kind::Pst => SourceKind::Pst,
        }
    }
}

#[derive(Deserialize)]
struct Source {
    kind: Kind,
    path: PathBuf,
}

#[derive(Deserialize)]
struct Import {
    account_id: i64,
    #[serde(flatten)]
    source: Source,
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

async fn plan(
    State(st): State<AppState>,
    b: Result<Json<Source>, JsonRejection>,
) -> Result<Json<Vec<PlannedFolder>>, ApiError> {
    let s = body(b)?;
    Ok(Json(st.service.import_plan(s.kind.into(), &s.path).await?))
}

async fn import(
    State(st): State<AppState>,
    b: Result<Json<Import>, JsonRejection>,
) -> Result<Json<ImportReport>, ApiError> {
    let i = body(b)?;
    let report =
        st.service.import_mail(i.account_id, i.source.kind.into(), &i.source.path, &|_| {}).await?;
    Ok(Json(report))
}

#[derive(Serialize)]
struct Profile {
    name: String,
    path: PathBuf,
    default: bool,
}

async fn profiles(State(st): State<AppState>) -> Json<Vec<Profile>> {
    Json(
        st.service
            .thunderbird_profiles()
            .into_iter()
            .map(|p| Profile { name: p.name, path: p.path, default: p.default })
            .collect(),
    )
}
