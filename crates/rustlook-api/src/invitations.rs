// SPDX-License-Identifier: GPL-3.0-or-later
//! Meeting invitations: the ones received by mail and the guests of an event.

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use rustlook_core::{Address, Attendance, Meeting, ReceivedInvitation};
use serde::{Deserialize, Serialize};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/messages/{id}/invitation", get(invitation))
        .route("/messages/{id}/invitation/answer", post(answer))
        .route("/messages/{id}/invitation/remove-event", post(remove_event))
        .route("/events/{id}/meeting", get(meeting).put(invite).delete(cancel))
        .route("/events/{id}/organizer", get(organizer))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

fn missing() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "not found".into())
}

async fn invitation(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<ReceivedInvitation> {
    st.service.invitation(id)?.map(Json).ok_or_else(missing)
}

#[derive(Deserialize)]
struct Answer {
    answer: Attendance,
    calendar_id: Option<i64>,
}

async fn answer(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<Answer>, JsonRejection>,
) -> ApiResult<ReceivedInvitation> {
    let a = body(b)?;
    Ok(Json(st.service.answer_invitation(id, a.answer, a.calendar_id).await?))
}

async fn remove_event(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.remove_cancelled(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn meeting(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Meeting> {
    st.service.store().meeting(id)?.map(Json).ok_or_else(missing)
}

#[derive(Serialize)]
struct Organizer {
    /// `null` if the event did not come from an invitation.
    organizer: Option<String>,
}

async fn organizer(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Organizer> {
    with_store(&st, |s| {
        s.event(id)?;
        Ok(Organizer { organizer: s.event_organizer(id)? })
    })
}

#[derive(Deserialize)]
struct Invite {
    account_id: i64,
    guests: Vec<Address>,
}

async fn invite(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<Invite>, JsonRejection>,
) -> ApiResult<Meeting> {
    let i = body(b)?;
    if i.guests.is_empty() {
        return Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, "`guests` is empty".into()));
    }
    let meeting = st.service.invite(id, i.account_id, &i.guests).await?;
    meeting.map(Json).ok_or_else(missing)
}

async fn cancel(State(st): State<AppState>, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    st.service.cancel_meeting(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn missing_and_invalid() {
        let secrets = std::sync::Arc::new(rustlook_secrets::MemorySecrets::default());
        let service = std::sync::Arc::new(rustlook_service::Service::in_memory(secrets).unwrap());
        let app = router(AppState { service, require_token: false });
        for (method, uri, body, status) in [
            ("GET", "/v1/messages/9/invitation", "", StatusCode::NOT_FOUND),
            ("GET", "/v1/events/9/meeting", "", StatusCode::NOT_FOUND),
            ("DELETE", "/v1/events/9/meeting", "", StatusCode::NOT_FOUND),
            (
                "PUT",
                "/v1/events/9/meeting",
                r#"{"account_id":1,"guests":[]}"#,
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                "POST",
                "/v1/messages/9/invitation/answer",
                r#"{"answer":"accepted"}"#,
                StatusCode::NOT_FOUND,
            ),
            (
                "POST",
                "/v1/messages/9/invitation/answer",
                r#"{"answer":"quizas"}"#,
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let req = Request::builder()
                .method(method)
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap();
            assert_eq!(app.clone().oneshot(req).await.unwrap().status(), status, "{method} {uri}");
        }
    }
}
