// SPDX-License-Identifier: GPL-3.0-or-later
//! Rutas de noticias (RSS/Atom).

use crate::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use rustlook_core::{Feed, FeedFilter, FeedItem, FeedRefresh, FeedUpdate};
use rustlook_service::feeds::OpmlImport;
use serde::{Deserialize, Serialize};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/feeds", get(list).post(subscribe))
        .route("/feeds/refresh", post(refresh_all))
        .route("/feeds/read", post(read_all))
        .route("/feeds/opml", get(export).post(import))
        .route("/feeds/{id}", get(one).patch(update).delete(remove))
        .route("/feeds/{id}/refresh", post(refresh))
        .route("/feeds/{id}/read", post(read_feed))
        .route("/feeds/{id}/items", get(feed_items))
        .route("/feed-items", get(all_items))
        .route("/feed-items/{id}", get(item).patch(patch_item).delete(delete_item))
}

fn bad(e: JsonRejection) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, e.body_text())
}

async fn list(State(st): State<AppState>) -> Result<Json<Vec<Feed>>, ApiError> {
    Ok(Json(st.service.store().feeds()?))
}

#[derive(Deserialize)]
struct Subscribe {
    url: String,
    folder: Option<String>,
}

async fn subscribe(
    State(st): State<AppState>,
    b: Result<Json<Subscribe>, JsonRejection>,
) -> Result<(StatusCode, Json<Feed>), ApiError> {
    let Json(s) = b.map_err(bad)?;
    let feed = st.service.subscribe_feed(&s.url, s.folder.as_deref()).await?;
    Ok((StatusCode::CREATED, Json(feed)))
}

async fn one(State(st): State<AppState>, Path(id): Path<i64>) -> Result<Json<Feed>, ApiError> {
    Ok(Json(st.service.store().feed(id)?))
}

async fn update(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<FeedUpdate>, JsonRejection>,
) -> Result<Json<Feed>, ApiError> {
    let Json(mut u) = b.map_err(bad)?;
    if let Some(url) = &u.url {
        u.url = Some(
            rustlook_core::validate_feed_url(url)
                .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?,
        );
    }
    Ok(Json(st.service.store().update_feed(id, &u)?))
}

async fn remove(State(st): State<AppState>, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    st.service.store().delete_feed(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn refresh(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<FeedRefresh>, ApiError> {
    Ok(Json(st.service.refresh_feed(id).await?))
}

async fn refresh_all(State(st): State<AppState>) -> Result<Json<Vec<FeedRefresh>>, ApiError> {
    Ok(Json(st.service.refresh_all_feeds().await?))
}

#[derive(Serialize)]
struct Marked {
    marked: u32,
}

async fn read_all(State(st): State<AppState>) -> Result<Json<Marked>, ApiError> {
    Ok(Json(Marked { marked: st.service.store().mark_feed_read(None)? }))
}

async fn read_feed(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Marked>, ApiError> {
    st.service.store().feed(id)?;
    Ok(Json(Marked { marked: st.service.store().mark_feed_read(Some(id))? }))
}

async fn export(State(st): State<AppState>) -> Result<impl IntoResponse, ApiError> {
    let opml = st.service.export_opml()?;
    Ok(([(header::CONTENT_TYPE, "text/x-opml; charset=utf-8")], opml))
}

async fn import(State(st): State<AppState>, body: String) -> Result<Json<OpmlImport>, ApiError> {
    Ok(Json(st.service.import_opml(&body)?))
}

#[derive(Deserialize)]
struct ItemsQuery {
    feed_id: Option<i64>,
    #[serde(default)]
    filter: FeedFilter,
    q: Option<String>,
    limit: Option<u32>,
}

fn items(
    st: &AppState,
    feed: Option<i64>,
    q: &ItemsQuery,
) -> Result<Json<Vec<FeedItem>>, ApiError> {
    let store = st.service.store();
    if let Some(id) = feed {
        store.feed(id)?;
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    Ok(Json(store.feed_items(feed, q.filter, q.q.as_deref(), limit)?))
}

async fn feed_items(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<ItemsQuery>,
) -> Result<Json<Vec<FeedItem>>, ApiError> {
    items(&st, Some(id), &q)
}

async fn all_items(
    State(st): State<AppState>,
    Query(q): Query<ItemsQuery>,
) -> Result<Json<Vec<FeedItem>>, ApiError> {
    items(&st, q.feed_id, &q)
}

#[derive(Serialize)]
struct ItemWithContent {
    #[serde(flatten)]
    item: FeedItem,
    /// HTML saneado (sin scripts).
    content: String,
}

async fn item(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<ItemWithContent>, ApiError> {
    let store = st.service.store();
    Ok(Json(ItemWithContent { item: store.feed_item(id)?, content: store.feed_item_content(id)? }))
}

#[derive(Deserialize)]
struct ItemPatch {
    is_read: Option<bool>,
    is_starred: Option<bool>,
}

async fn patch_item(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    b: Result<Json<ItemPatch>, JsonRejection>,
) -> Result<Json<FeedItem>, ApiError> {
    let Json(p) = b.map_err(bad)?;
    let store = st.service.store();
    store.feed_item(id)?;
    if let Some(r) = p.is_read {
        store.set_feed_item_read(id, r)?;
    }
    if let Some(s) = p.is_starred {
        store.set_feed_item_starred(id, s)?;
    }
    Ok(Json(store.feed_item(id)?))
}

async fn delete_item(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    st.service.store().delete_feed_item(id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
#[path = "feeds_tests.rs"]
mod tests;
