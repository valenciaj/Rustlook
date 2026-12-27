// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendar and contacts routes.

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
};
use chrono::{DateTime, Utc};
use rustlook_core::DavAccount;
use rustlook_core::{
    AddressBook, Calendar, Contact, Event, NewCalendar, NewContact, NewEvent, Occurrence,
    SyncConflict,
};
use rustlook_service::dav::DavSyncReport;
use serde::{Deserialize, Serialize};

/// At most 366 days per agenda query.
const MAX_RANGE_DAYS: i64 = 366;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/calendars", get(list_calendars).post(add_calendar))
        .route("/calendars/{id}", axum::routing::delete(delete_calendar))
        .route("/agenda", get(agenda))
        .route("/events", axum::routing::post(add_event))
        .route("/events/{id}", get(get_event).put(update_event).delete(delete_event))
        .route("/address-books", get(list_address_books))
        .route("/contacts", get(search_contacts).post(add_contact))
        .route("/contacts/{id}", get(get_contact).put(update_contact).delete(delete_contact))
        .route("/dav-accounts", get(list_dav_accounts).post(add_dav_account))
        .route("/dav-accounts/cloud", axum::routing::post(link_cloud))
        .route("/dav-accounts/{id}", axum::routing::delete(delete_dav_account))
        .route("/sync-conflicts", get(list_sync_conflicts))
        .route("/sync-conflicts/{id}/resolve", axum::routing::post(resolve_sync_conflict))
        .route("/dav-accounts/{id}/sync", axum::routing::post(sync_dav_account))
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    b.map(|Json(v)| v).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))
}

async fn list_calendars(State(st): State<AppState>) -> ApiResult<Vec<Calendar>> {
    with_store(&st, |s| s.calendars())
}

async fn add_calendar(
    State(st): State<AppState>,
    b: Result<Json<NewCalendar>, JsonRejection>,
) -> Result<(StatusCode, Json<Calendar>), ApiError> {
    let c = body(b)?;
    let cal = st.service.store().add_calendar(&c)?;
    Ok((StatusCode::CREATED, Json(cal)))
}

async fn delete_calendar(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_calendar(id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct AgendaParams {
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    calendar_id: Option<i64>,
}

async fn agenda(
    State(st): State<AppState>,
    Query(p): Query<AgendaParams>,
) -> ApiResult<Vec<Occurrence>> {
    if p.to <= p.from || p.to - p.from > chrono::Duration::days(MAX_RANGE_DAYS) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("`to` must be later than `from`, at most {MAX_RANGE_DAYS} days"),
        ));
    }
    Ok(Json(st.service.agenda(p.from, p.to, p.calendar_id)?))
}

async fn add_event(
    State(st): State<AppState>,
    b: Result<Json<NewEvent>, JsonRejection>,
) -> Result<(StatusCode, Json<Event>), ApiError> {
    let e = body(b)?;
    let ev = st.service.store().add_event(&e)?;
    Ok((StatusCode::CREATED, Json(ev)))
}

async fn get_event(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Event> {
    with_store(&st, |s| s.event(id))
}

async fn update_event(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<NewEvent>, JsonRejection>,
) -> ApiResult<Event> {
    let e = body(b)?;
    with_store(&st, |s| s.update_event(id, &e))
}

async fn delete_event(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_event(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_address_books(State(st): State<AppState>) -> ApiResult<Vec<AddressBook>> {
    with_store(&st, |s| s.address_books())
}

#[derive(Deserialize)]
struct ContactSearch {
    #[serde(default)]
    q: String,
    #[serde(default = "default_limit")]
    limit: usize,
}

fn default_limit() -> usize {
    50
}

async fn search_contacts(
    State(st): State<AppState>,
    Query(p): Query<ContactSearch>,
) -> ApiResult<Vec<Contact>> {
    with_store(&st, |s| s.search_contacts(&p.q, p.limit.clamp(1, 500)))
}

async fn add_contact(
    State(st): State<AppState>,
    b: Result<Json<NewContact>, JsonRejection>,
) -> Result<(StatusCode, Json<Contact>), ApiError> {
    let c = body(b)?;
    let contact = st.service.store().add_contact(&c)?;
    Ok((StatusCode::CREATED, Json(contact)))
}

async fn get_contact(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Contact> {
    with_store(&st, |s| s.contact(id))
}

async fn update_contact(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<NewContact>, JsonRejection>,
) -> ApiResult<Contact> {
    let c = body(b)?;
    with_store(&st, |s| s.update_contact(id, &c))
}

async fn delete_contact(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_contact(id)?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- CalDAV/CardDAV accounts ----------

async fn list_dav_accounts(State(st): State<AppState>) -> ApiResult<Vec<DavAccount>> {
    Ok(Json(st.service.dav_accounts()?))
}

#[derive(Deserialize)]
struct NewDavAccount {
    #[serde(default)]
    name: String,
    url: String,
    username: String,
    password: String,
}

#[derive(Serialize)]
struct DavAccountCreated {
    account: DavAccount,
    sync: DavSyncReport,
}

async fn add_dav_account(
    State(st): State<AppState>,
    b: Result<Json<NewDavAccount>, JsonRejection>,
) -> Result<(StatusCode, Json<DavAccountCreated>), ApiError> {
    let n = body(b)?;
    let (account, sync) =
        st.service.add_dav_account(&n.name, &n.url, &n.username, &n.password).await?;
    Ok((StatusCode::CREATED, Json(DavAccountCreated { account, sync })))
}

async fn delete_dav_account(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.remove_dav_account(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn sync_dav_account(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<DavSyncReport> {
    Ok(Json(st.service.sync_dav(id).await?))
}

async fn list_sync_conflicts(State(st): State<AppState>) -> ApiResult<Vec<SyncConflict>> {
    with_store(&st, |s| s.sync_conflicts())
}

#[derive(Deserialize)]
struct Resolve {
    #[serde(rename = "use")]
    version: Version,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Version {
    Local,
    Server,
}

async fn resolve_sync_conflict(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<Resolve>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let want_local = body(b)?.version == Version::Local;
    let store = st.service.store();
    let conflict = store.sync_conflicts()?.into_iter().find(|c| c.id == id);
    let kept_local = conflict.ok_or(rustlook_store::Error::NotFound)?.kept_local;
    store.resolve_conflict(id, want_local != kept_local)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct LinkCloud {
    account_id: i64,
}

async fn link_cloud(
    State(st): State<AppState>,
    b: Result<Json<LinkCloud>, JsonRejection>,
) -> Result<(StatusCode, Json<DavAccountCreated>), ApiError> {
    let n = body(b)?;
    let (account, sync) = st.service.link_cloud(n.account_id).await?;
    Ok((StatusCode::CREATED, Json(DavAccountCreated { account, sync })))
}
