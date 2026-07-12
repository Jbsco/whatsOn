/*******************************************************************************
 *  Queue API - Ad-hoc playlist queue endpoints
 *
 *  A single shared, ephemeral queue (see shared_state::PlaylistQueue) that
 *  plays through the standard streaming path under the reserved channel id
 *  "queue". Clients enqueue indexed media via a library search, remove
 *  items by uid, and watch the queue like any other channel.
 ******************************************************************************/

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::core::types::MediaId;
use crate::web::AppState;

/// Library search parameters
#[derive(Debug, Deserialize, Default)]
pub struct LibraryParams {
    /// Case-insensitive substring filter on title or path
    pub q: Option<String>,
    /// Maximum results (default 200)
    pub limit: Option<usize>,
}

#[derive(Serialize)]
pub struct LibraryItemInfo {
    pub id: String,
    pub title: String,
    pub path: String,
    pub duration_seconds: i64,
}

#[derive(Serialize)]
pub struct LibraryResponse {
    pub items: Vec<LibraryItemInfo>,
    pub total_matches: usize,
}

/// Queue snapshot response
#[derive(Serialize)]
pub struct QueueResponse {
    pub current: Option<QueueCurrentInfo>,
    pub items: Vec<QueueItemInfo>,
}

#[derive(Serialize)]
pub struct QueueCurrentInfo {
    pub uid: u64,
    pub title: String,
    pub duration_seconds: i64,
    pub offset_seconds: i64,
}

#[derive(Serialize)]
pub struct QueueItemInfo {
    pub uid: u64,
    pub title: String,
    pub duration_seconds: i64,
}

#[derive(Deserialize)]
pub struct EnqueueRequest {
    pub media_id: String,
}

#[derive(Deserialize)]
pub struct ReorderRequest {
    /// Desired order of the pending items (uids); head is never moved
    pub order: Vec<u64>,
}

#[derive(Serialize)]
pub struct EnqueueResponse {
    pub uid: u64,
}

/// GET /api/library — browse/search indexed media for the queue picker
pub async fn list_library(
    State(state): State<AppState>,
    Query(params): Query<LibraryParams>,
) -> Result<Json<LibraryResponse>, StatusCode> {
    let media = state
        .db
        .get_all_media()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let needle = params.q.unwrap_or_default().to_lowercase();
    let limit = params.limit.unwrap_or(200).min(1000);

    let mut matches: Vec<_> = media
        .into_iter()
        .filter(|m| {
            needle.is_empty()
                || m.display_name().to_lowercase().contains(&needle)
                || m.path.to_string_lossy().to_lowercase().contains(&needle)
        })
        .collect();
    matches.sort_by(|a, b| a.path.cmp(&b.path));

    let total_matches = matches.len();
    let items = matches
        .into_iter()
        .take(limit)
        .map(|m| LibraryItemInfo {
            id: m.id.0.clone(),
            title: m.display_name(),
            path: m.path.to_string_lossy().to_string(),
            duration_seconds: m.duration.num_seconds(),
        })
        .collect();

    Ok(Json(LibraryResponse {
        items,
        total_matches,
    }))
}

/// GET /api/queue — current item + pending items
pub async fn get_queue(State(state): State<AppState>) -> Json<QueueResponse> {
    let now = Utc::now();
    let mut queue = state.queue.write().await;

    let started = queue.started_at();
    let items = queue.snapshot(now);

    let current = items.first().zip(started).map(|(head, started)| {
        QueueCurrentInfo {
            uid: head.uid,
            title: head.media.display_name(),
            duration_seconds: head.media.duration.num_seconds(),
            offset_seconds: (now - started).num_seconds().max(0),
        }
    });

    let pending = items
        .iter()
        .skip(1)
        .map(|i| QueueItemInfo {
            uid: i.uid,
            title: i.media.display_name(),
            duration_seconds: i.media.duration.num_seconds(),
        })
        .collect();

    Json(QueueResponse {
        current,
        items: pending,
    })
}

/// POST /api/queue — enqueue an indexed media item
pub async fn enqueue(
    State(state): State<AppState>,
    Json(req): Json<EnqueueRequest>,
) -> Result<Json<EnqueueResponse>, StatusCode> {
    let media = state
        .db
        .get_media(&MediaId::new(&req.media_id))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;

    let uid = state.queue.write().await.enqueue(media, Utc::now());
    Ok(Json(EnqueueResponse { uid }))
}

/// PUT /api/queue/order — reorder the pending items to the given uid order
pub async fn reorder(
    State(state): State<AppState>,
    Json(req): Json<ReorderRequest>,
) -> StatusCode {
    state
        .queue
        .write()
        .await
        .set_pending_order(&req.order, Utc::now());
    StatusCode::NO_CONTENT
}

/// DELETE /api/queue/:uid — remove an item (removing the playing item skips it)
pub async fn remove(
    State(state): State<AppState>,
    Path(uid): Path<u64>,
) -> StatusCode {
    if state.queue.write().await.remove(uid, Utc::now()) {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_FOUND
    }
}
