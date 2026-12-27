// SPDX-License-Identifier: GPL-3.0-or-later
//! Calendar and contacts routes.

use crate::{ApiError, ApiResult, AppState, with_store};
use axum::{
    Json, Router,
    body::Bytes,
    extract::rejection::JsonRejection,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::{DateTime, Utc};
use rustlook_core::DavAccount;
use rustlook_core::{
    AddressBook, Calendar, Contact, ContactGroup, DuplicateSet, Event, NewCalendar, NewContact,
    NewContactGroup, NewEvent, Occurrence, SyncConflict,
};
use rustlook_service::contacts::MergePreview;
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
        .route("/contacts/duplicates", get(duplicate_contacts))
        .route("/contacts/duplicates/dismiss", axum::routing::post(dismiss_duplicates))
        .route("/contacts/merge/preview", axum::routing::post(preview_merge))
        .route("/contacts/merge", axum::routing::post(merge_contacts))
        .route("/contact-categories", get(contact_categories))
        .route("/contacts/{id}", get(get_contact).put(update_contact).delete(delete_contact))
        .route("/contacts/{id}/photo", get(contact_photo))
        .route("/messages/{id}/avatar", get(sender_avatar))
        .route("/contact-groups", get(list_contact_groups).post(add_contact_group))
        .route(
            "/contact-groups/{id}",
            get(get_contact_group).put(update_contact_group).delete(delete_contact_group),
        )
        .route("/dav-accounts", get(list_dav_accounts).post(add_dav_account))
        .route("/dav-accounts/cloud", axum::routing::post(link_cloud))
        .route("/dav-accounts/{id}", axum::routing::delete(delete_dav_account))
        .route("/sync-conflicts", get(list_sync_conflicts))
        .route("/sync-conflicts/{id}/resolve", axum::routing::post(resolve_sync_conflict))
        .route("/dav-accounts/{id}/sync", axum::routing::post(sync_dav_account))
}

fn picture(data: Option<Vec<u8>>) -> Result<Response, ApiError> {
    let known = data.and_then(|d| Some((rustlook_core::photo::media_type(&d)?, d)));
    let Some((kind, data)) = known else {
        return Err(rustlook_store::Error::NotFound.into());
    };
    Ok(([(header::CONTENT_TYPE, kind)], data).into_response())
}

async fn contact_photo(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let data = st.service.store().contact_photo(id)?;
    picture(data)
}

async fn sender_avatar(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let avatar = st.service.sender_avatars(&[id])?.remove(&id);
    picture(avatar.map(|a| a.data.to_vec()))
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

async fn contact_categories(State(st): State<AppState>) -> ApiResult<Vec<String>> {
    with_store(&st, |s| s.contact_categories())
}

async fn duplicate_contacts(State(st): State<AppState>) -> ApiResult<Vec<DuplicateSet>> {
    with_store(&st, |s| s.duplicate_contacts())
}

#[derive(Deserialize)]
struct ContactIds {
    contact_ids: Vec<i64>,
}

async fn dismiss_duplicates(
    State(st): State<AppState>,
    b: Result<Json<ContactIds>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let ids = body(b)?.contact_ids;
    st.service.store().mark_contacts_different(&ids)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn preview_merge(
    State(st): State<AppState>,
    b: Result<Json<ContactIds>, JsonRejection>,
) -> ApiResult<MergePreview> {
    Ok(Json(st.service.preview_merge(&body(b)?.contact_ids)?))
}

async fn merge_contacts(
    State(st): State<AppState>,
    b: Result<Json<ContactIds>, JsonRejection>,
) -> ApiResult<Contact> {
    let ids = body(b)?.contact_ids;
    with_store(&st, |s| s.merge_contacts(&ids))
}

async fn list_contact_groups(State(st): State<AppState>) -> ApiResult<Vec<ContactGroup>> {
    with_store(&st, |s| s.contact_groups())
}

async fn add_contact_group(
    State(st): State<AppState>,
    b: Result<Json<NewContactGroup>, JsonRejection>,
) -> Result<(StatusCode, Json<ContactGroup>), ApiError> {
    let g = body(b)?;
    let group = st.service.store().add_contact_group(&g)?;
    Ok((StatusCode::CREATED, Json(group)))
}

async fn get_contact_group(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<ContactGroup> {
    with_store(&st, |s| s.contact_group(id))
}

async fn update_contact_group(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<NewContactGroup>, JsonRejection>,
) -> ApiResult<ContactGroup> {
    let g = body(b)?;
    with_store(&st, |s| s.update_contact_group(id, &g))
}

async fn delete_contact_group(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_contact_group(id)?;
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
