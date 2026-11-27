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

use crate::core::types::{MediaId, MediaType};
use crate::web::library_search;
use crate::web::AppState;

/// Library search parameters
#[derive(Debug, Deserialize, Default)]
pub struct LibraryParams {
    /// Search words, fuzzy-matched on title, nearest folders and path;
    /// empty lists the library in path order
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
    /// false = building/paused: nothing plays or advances until /start
    pub playing: bool,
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
pub struct EnqueueFilesRequest {
    /// Absolute paths of media files (from the browse API) to enqueue in order.
    pub paths: Vec<String>,
}

#[derive(Serialize)]
pub struct EnqueueFilesResponse {
    /// uids assigned to the files that were enqueued, in request order.
    pub uids: Vec<u64>,
    /// paths that could not be enqueued (not under a root, missing, unprobeable).
    pub failed: Vec<String>,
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
    // #82: served from the in-memory media cache, not a DB scan
    let media = state
        .media()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let query = library_search::Query::parse(params.q.as_deref().unwrap_or(""));
    let limit = params.limit.unwrap_or(200).min(1000);

    let response = tokio::task::spawn_blocking(move || {
        let (picked, total_matches) = if query.is_empty() {
            let mut all: Vec<usize> = (0..media.len()).collect();
            all.sort_by(|&a, &b| media[a].path.cmp(&media[b].path));
            let total = all.len();
            all.truncate(limit);
            (all, total)
        } else {
            library_search::index_for(&media).search(&media, &query, limit)
        };
        let items = picked
            .into_iter()
            .map(|i| {
                let m = &media[i];
                LibraryItemInfo {
                    id: m.id.0.clone(),
                    title: m.display_name(),
                    path: m.path.to_string_lossy().to_string(),
                    duration_seconds: m.duration.num_seconds(),
                }
            })
            .collect();
        LibraryResponse {
            items,
            total_matches,
        }
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(response))
}

/// GET /api/queue — current item + pending items
pub async fn get_queue(State(state): State<AppState>) -> Json<QueueResponse> {
    let now = Utc::now();
    let queue = state.queue.read().await;

    let started = queue.started_at();
    let playing = queue.is_playing();
    let items = queue.snapshot();

    let current = items
        .first()
        .zip(started)
        .map(|(head, started)| QueueCurrentInfo {
            uid: head.uid,
            title: head.media.display_name(),
            duration_seconds: head.media.duration.num_seconds(),
            offset_seconds: (now - started).num_seconds().max(0),
        });

    // While building/paused there is no on-screen head: every item is
    // pending (and reorderable, including position 0).
    let pending = items
        .iter()
        .skip(usize::from(current.is_some()))
        .map(|i| QueueItemInfo {
            uid: i.uid,
            title: i.media.display_name(),
            duration_seconds: i.media.duration.num_seconds(),
        })
        .collect();

    Json(QueueResponse {
        current,
        items: pending,
        playing,
    })
}

/// POST /api/queue/start — begin (or resume) playback. Anchors the clock at
/// press time, so item 1 plays from 0:00 no matter how long the list took to
/// build (#59). No-op (returns playing:false) on an empty queue.
pub async fn start(State(state): State<AppState>) -> Json<serde_json::Value> {
    let playing = state.queue.write().await.start(Utc::now());
    Json(serde_json::json!({ "playing": playing }))
}

/// POST /api/queue/advance — the player reports that the head item ended
/// (natural `ended` or a skip): #73/#39, the ONLY forward motion the queue
/// has. The reported uid makes racing duplicate reports idempotent.
#[derive(Deserialize)]
pub struct AdvanceRequest {
    pub uid: u64,
}

pub async fn advance(
    State(state): State<AppState>,
    Json(req): Json<AdvanceRequest>,
) -> Json<serde_json::Value> {
    let mut q = state.queue.write().await;
    let advanced = q.advance(req.uid, Utc::now());
    // #73: hand the player the next head so it can declare the new
    // duration to MSE before opening the session (no 3 s poll lag).
    let next = q.snapshot().first().map(|h| {
        serde_json::json!({
            "uid": h.uid,
            "duration_seconds": h.media.duration.num_seconds(),
        })
    });
    Json(serde_json::json!({
        "advanced": advanced,
        "playing": q.is_playing(),
        "next": next,
    }))
}

/// POST /api/queue/diag — #105: the VOD player's self-diagnostics land in
/// the server journal, so field reproductions carry the client's story
/// without anyone reading a browser console. Body is length-capped.
#[derive(Deserialize)]
pub struct DiagRequest {
    pub msg: String,
}

pub async fn diag(Json(req): Json<DiagRequest>) -> axum::http::StatusCode {
    let msg: String = req.msg.chars().take(400).collect();
    tracing::info!("[vod-client] {}", msg);
    axum::http::StatusCode::NO_CONTENT
}

/// POST /api/queue/pause — freeze playback, retaining the head's position.
pub async fn pause(State(state): State<AppState>) -> Json<serde_json::Value> {
    state.queue.write().await.pause(Utc::now());
    Json(serde_json::json!({ "playing": false }))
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

    let uid = state.queue.write().await.enqueue(media);
    Ok(Json(EnqueueResponse { uid }))
}

/// POST /api/queue/files — enqueue browsed media files by path.
///
/// Works for media that is not in the indexed DB (e.g. a movies dir): each
/// path is confined to a browse root, then probed with ffprobe for its
/// duration. Files that fail any check are reported in `failed`, not fatal.
pub async fn enqueue_files(
    State(state): State<AppState>,
    Json(req): Json<EnqueueFilesRequest>,
) -> Json<EnqueueFilesResponse> {
    use crate::core::media::MediaItem;
    use crate::indexer::metadata::MetadataExtractor;
    use crate::indexer::scanner::MediaScanner;

    let roots = crate::web::browse::browse_roots(&state);
    let mut uids = Vec::new();
    let mut failed = Vec::new();

    for raw in req.paths {
        let canon = match std::path::PathBuf::from(&raw).canonicalize() {
            Ok(c) => c,
            Err(_) => {
                failed.push(raw);
                continue;
            }
        };
        if !crate::web::browse::under_root(&canon, &roots)
            || !canon.is_file()
            || MediaScanner::get_media_type(&canon).is_none()
        {
            failed.push(raw);
            continue;
        }

        // Probe duration/metadata off the async runtime (ffprobe blocks).
        let probe_path = canon.clone();
        let probed = tokio::task::spawn_blocking(move || {
            MetadataExtractor::extract_metadata_sync(&probe_path)
        })
        .await;
        let (duration, metadata) = match probed {
            Ok(Ok(v)) => v,
            _ => {
                failed.push(raw);
                continue;
            }
        };
        let media_type = MediaScanner::get_media_type(&canon).unwrap_or(MediaType::Video);
        let mut item = MediaItem::new(MediaId::generate(), canon.clone(), duration, media_type);
        item.metadata = metadata;
        let uid = state.queue.write().await.enqueue(item);
        uids.push(uid);
    }

    Json(EnqueueFilesResponse { uids, failed })
}

/// PUT /api/queue/order — reorder the pending items to the given uid order
pub async fn reorder(State(state): State<AppState>, Json(req): Json<ReorderRequest>) -> StatusCode {
    state.queue.write().await.set_pending_order(&req.order);
    StatusCode::NO_CONTENT
}

/// DELETE /api/queue/:uid — remove an item (removing the playing item skips it)
pub async fn remove(State(state): State<AppState>, Path(uid): Path<u64>) -> StatusCode {
    if state.queue.write().await.remove(uid, Utc::now()) {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_FOUND
    }
}
