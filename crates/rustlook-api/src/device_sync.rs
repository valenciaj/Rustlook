// SPDX-License-Identifier: GPL-3.0-or-later
//! Sync between the user's devices. Starting and stopping it, and its code, are only for the
//! application: whoever has the code can read everything that is synced.

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::State,
    routing::{get, post},
};
use rustlook_service::device_sync::{DeviceSyncReport, DeviceSyncStatus};

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/device-sync", get(status)).route("/device-sync/run", post(run))
}

async fn status(State(st): State<AppState>) -> Result<Json<DeviceSyncStatus>, ApiError> {
    Ok(Json(st.service.device_sync_status()?))
}

async fn run(State(st): State<AppState>) -> Result<Json<DeviceSyncReport>, ApiError> {
    Ok(Json(st.service.sync_devices().await?))
}

#[cfg(test)]
mod tests {
    use crate::router;
    use crate::tests::{get, send, state};
    use axum::http::StatusCode;
    use rustlook_core::config::{DeviceSyncConfig, SyncPlace};
    use rustlook_service::device_sync::Start;

    #[tokio::test]
    async fn status_and_run() {
        let st = state(false);
        let app = router(st.clone());
        let (s, v) = get(app.clone(), "/v1/device-sync", None).await;
        assert_eq!((s, v["enabled"].as_bool()), (StatusCode::OK, Some(false)));
        let (s, _) = send(app.clone(), "POST", "/v1/device-sync/run", None, None).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);

        let dir = tempfile::tempdir().unwrap();
        let conf = DeviceSyncConfig {
            device_name: "Torre".into(),
            place: SyncPlace::Folder,
            folder: dir.path().to_str().unwrap().into(),
            ..Default::default()
        };
        st.service.start_device_sync(&conf, Start::First { replace: false }).await.unwrap();
        let (s, v) = send(app.clone(), "POST", "/v1/device-sync/run", None, None).await;
        assert_eq!((s, v["sent"].as_i64()), (StatusCode::OK, Some(6)), "{v}");
        let (s, v) = get(app.clone(), "/v1/device-sync", None).await;
        assert_eq!((s, v["devices"][0]["name"].as_str()), (StatusCode::OK, Some("Torre")));
        assert!(v["last_sync"].is_string());
    }
}
