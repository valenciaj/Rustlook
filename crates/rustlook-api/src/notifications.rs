// SPDX-License-Identifier: GPL-3.0-or-later
//! Notification rules. The switches are in the settings (`/settings`).

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, patch},
};
use rustlook_core::{NewNotificationRule, NotificationRule};
use serde::Deserialize;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/notification-rules", get(list).post(add))
        .route("/notification-rules/{id}", patch(change).delete(remove))
}

async fn list(State(st): State<AppState>) -> ApiResult<Vec<NotificationRule>> {
    with_store(&st, |s| s.notification_rules())
}

async fn add(
    State(st): State<AppState>,
    b: Result<Json<NewNotificationRule>, JsonRejection>,
) -> Result<(StatusCode, Json<NotificationRule>), ApiError> {
    let Json(r) = b.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let rule = st.service.store().add_notification_rule(&r)?;
    Ok((StatusCode::CREATED, Json(rule)))
}

#[derive(Deserialize)]
struct Change {
    enabled: Option<bool>,
    position: Option<usize>,
}

async fn change(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<Change>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(c) = b.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let store = st.service.store();
    if let Some(on) = c.enabled {
        store.set_notification_rule_enabled(id, on)?;
    }
    if let Some(position) = c.position {
        store.move_notification_rule(id, position)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(State(st): State<AppState>, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    st.service.store().delete_notification_rule(id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use crate::router;
    use crate::tests::{get, send, state};
    use axum::http::StatusCode;
    use serde_json::json;

    #[tokio::test]
    async fn notification_rules() {
        let app = router(state(false));
        let url = "/v1/notification-rules";
        let post = async |b| send(app.clone(), "POST", url, None, Some(b)).await;
        let (s, first) = post(json!({
            "kind": "mail", "action": "urgent", "account_id": 1, "folder_id": 1,
            "sender": "jefa@example.com", "priority": "high"
        }))
        .await;
        assert_eq!((s, first["enabled"].as_bool()), (StatusCode::CREATED, Some(true)), "{first}");
        let (s, second) = post(json!({"kind": "news", "action": "mute"})).await;
        assert_eq!(s, StatusCode::CREATED);
        for (body, status) in [
            (json!({"kind": "mail"}), StatusCode::BAD_REQUEST),
            (json!({"kind": "mail", "action": "mute", "folder_id": 99}), StatusCode::NOT_FOUND),
            (
                json!({"kind": "event", "action": "mute", "sender": "ana"}),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
        ] {
            assert_eq!(post(body).await.0, status);
        }

        let one = format!("{url}/{}", second["id"]);
        let change = json!({"enabled": false, "position": 0});
        let (s, _) = send(app.clone(), "PATCH", &one, None, Some(change)).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let (_, v) = get(app.clone(), url, None).await;
        assert_eq!((&v[0]["id"], &v[0]["enabled"]), (&second["id"], &json!(false)));
        assert_eq!(v[1], first);
        let (s, _) = send(app.clone(), "DELETE", &one, None, None).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let (s, _) = send(app.clone(), "PATCH", &one, None, Some(json!({"position": 1}))).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
}
