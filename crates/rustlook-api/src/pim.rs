// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendar and contacts routes.

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    body::Bytes,
    extract::rejection::JsonRejection,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use chrono::{DateTime, Utc};
use rustlook_core::DavAccount;
use rustlook_core::{
    AddressBook, Calendar, Contact, Event, NewCalendar, NewContact, NewEvent, Occurrence,
};
use rustlook_service::dav::DavSyncReport;
use rustlook_service::pim_files::{self, CalendarImport, ContactsImport};
use serde::{Deserialize, Serialize};

/// At most 366 days per agenda query.
const MAX_RANGE_DAYS: i64 = 366;

/// Contacts files carry the photos inside.
const MAX_FILE: usize = 64 * 1024 * 1024;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/calendars", get(list_calendars).post(add_calendar))
        .route("/calendars/{id}", axum::routing::delete(delete_calendar))
        .route(
            "/calendars/{id}/ics",
            get(export_calendar).post(import_calendar).layer(DefaultBodyLimit::max(MAX_FILE)),
        )
        .route("/agenda", get(agenda))
        .route("/events", axum::routing::post(add_event))
        .route("/events/{id}", get(get_event).put(update_event).delete(delete_event))
        .route("/address-books", get(list_address_books))
        .route(
            "/address-books/{id}/vcf",
            get(export_contacts).post(import_contacts).layer(DefaultBodyLimit::max(MAX_FILE)),
        )
        .route("/contacts", get(search_contacts).post(add_contact))
        .route("/contacts/{id}", get(get_contact).put(update_contact).delete(delete_contact))
        .route("/dav-accounts", get(list_dav_accounts).post(add_dav_account))
        .route("/dav-accounts/cloud", axum::routing::post(link_cloud))
        .route("/dav-accounts/{id}", axum::routing::delete(delete_dav_account))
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

async fn export_calendar(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let ics = st.service.export_calendar(Some(id))?;
    Ok(([(header::CONTENT_TYPE, "text/calendar; charset=utf-8")], ics))
}

async fn import_calendar(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<CalendarImport> {
    Ok(Json(st.service.import_calendar(id, pim_files::read_calendar(&body)?)?))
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

async fn export_contacts(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let vcf = st.service.export_contacts(Some(id))?;
    Ok(([(header::CONTENT_TYPE, "text/vcard; charset=utf-8")], vcf))
}

async fn import_contacts(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    body: Bytes,
) -> ApiResult<ContactsImport> {
    Ok(Json(st.service.import_contacts(id, pim_files::read_contacts(&body)?)?))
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
