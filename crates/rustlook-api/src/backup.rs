// SPDX-License-Identifier: GPL-3.0-or-later
//! Backup routes. Only to the folder and with the password chosen on this computer: a backup
//! holds every password, so a token must not be enough to get one that can be opened. For the
//! same reason, restoring is not here.

use crate::{ApiError, ApiResult, AppState};
use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use rustlook_service::backup::BackupFile;

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/backups", get(list).post(back_up))
}

async fn list(State(st): State<AppState>) -> ApiResult<Vec<BackupFile>> {
    Ok(Json(st.service.backups().await?))
}

async fn back_up(State(st): State<AppState>) -> Result<(StatusCode, Json<BackupFile>), ApiError> {
    Ok((StatusCode::CREATED, Json(st.service.back_up_to_folder().await?)))
}

#[cfg(test)]
mod tests {
    use crate::router;
    use crate::tests::{get, send, state};
    use axum::http::StatusCode;
    use serde_json::json;

    #[tokio::test]
    async fn backups_in_the_chosen_folder() {
        let st = state(false);
        let app = router(st.clone());
        let url = "/v1/backups";
        assert_eq!(get(app.clone(), url, None).await, (StatusCode::OK, json!([])));
        let (s, v) = send(app.clone(), "POST", url, None, None).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");

        // The folder cannot be chosen from here; the rest can.
        let patch = json!({"backup": {"folder": "/tmp"}});
        let (s, _) = send(app.clone(), "PATCH", "/v1/settings", None, Some(patch)).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        let patch = json!({"backup": {"auto": true, "keep": 3}});
        let (s, v) = send(app.clone(), "PATCH", "/v1/settings", None, Some(patch)).await;
        assert_eq!((s, v["backup"]["keep"].as_i64()), (StatusCode::OK, Some(3)));

        let dir = tempfile::tempdir().unwrap();
        let mut c = st.service.settings();
        c.backup.folder = dir.path().to_str().unwrap().into();
        st.service.set_settings(&c);
        st.service.set_backup_password("una contraseña").await.unwrap();
        let (s, made) = send(app.clone(), "POST", url, None, None).await;
        assert_eq!(s, StatusCode::CREATED, "{made}");
        assert!(made["size"].as_u64().is_some_and(|n| n > 0));
        assert_eq!(get(app, url, None).await, (StatusCode::OK, json!([made])));
    }
}
