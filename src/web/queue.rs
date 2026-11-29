/*******************************************************************************
 *  Queue API - Ad-hoc playlist queue endpoints
 *
 *  A single shared queue (see shared_state::PlaylistQueue) that plays
 *  through the standard streaming path under the reserved channel id
 *  "queue". Clients enqueue indexed media via a library search, remove
 *  items by uid, and watch the queue like any other channel. Every handler
 *  that changes the queue saves it, so a restart brings it back (#115).
 ******************************************************************************/

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::core::types::{MediaId, MediaType};
use crate::shared_state::PlaylistQueue;
use crate::web::library_search;
use crate::web::sessions;
use crate::web::AppState;

/// Which session's queue a request means (#120). Without one it is the
/// queue that everyone shares, which is what clients from before sessions
/// ask for.
#[derive(Debug, Deserialize, Default)]
pub struct SessionParam {
    pub session: Option<String>,
    /// The client that asks. A client's session lets only its driver change
    /// the queue while anyone is present in it.
    pub client: Option<String>,
}

/// 403 when the asking client may not change the queue it names, 404 when
/// that session does not exist.
async fn may_change(state: &AppState, which: &SessionParam) -> Result<(), StatusCode> {
    sessions::may_change(state, which.session.as_deref(), which.client.as_deref()).await
}

/// That queue, or 404 for a session that does not exist.
async fn queue_of(
    state: &AppState,
    which: &SessionParam,
) -> Result<std::sync::Arc<tokio::sync::RwLock<PlaylistQueue>>, StatusCode> {
    sessions::queue_for(state, which.session.as_deref())
        .await
        .ok_or(StatusCode::NOT_FOUND)
}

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
    /// #120: client id of whoever drives this session now. None when nobody
    /// is present in it, and for the queue that everyone shares.
    pub driver: Option<String>,
    pub driver_name: Option<String>,
    /// Clients that are in this session now.
    pub members: Vec<sessions::MemberView>,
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
pub async fn get_queue(
    State(state): State<AppState>,
    Query(which): Query<SessionParam>,
) -> Result<Json<QueueResponse>, StatusCode> {
    let now = Utc::now();
    let queue = queue_of(&state, &which).await?;
    let queue = queue.read().await;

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

    drop(queue);
    let crew = sessions::crew_for(&state, which.session.as_deref()).await;
    Ok(Json(QueueResponse {
        current,
        items: pending,
        playing,
        driver: crew.driver,
        driver_name: crew.driver_name,
        members: crew.members,
    }))
}

/// POST /api/queue/start — begin (or resume) playback. Anchors the clock at
/// press time, so item 1 plays from 0:00 no matter how long the list took to
/// build (#59). No-op (returns playing:false) on an empty queue.
pub async fn start(
    State(state): State<AppState>,
    Query(which): Query<SessionParam>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let queue = queue_of(&state, &which).await?;
    may_change(&state, &which).await?;
    let playing = queue.write().await.start(Utc::now());
    sessions::persist_for(&state, which.session.as_deref()).await;
    Ok(Json(serde_json::json!({ "playing": playing })))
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
    Query(which): Query<SessionParam>,
    Json(req): Json<AdvanceRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let queue = queue_of(&state, &which).await?;
    may_change(&state, &which).await?;
    let (advanced, playing, next) = {
        let mut q = queue.write().await;
        let advanced = q.advance(req.uid, Utc::now());
        // #73: hand the player the next head so it can declare the new
        // duration to MSE before opening the session (no 3 s poll lag).
        let next = q.snapshot().first().map(|h| {
            serde_json::json!({
                "uid": h.uid,
                "duration_seconds": h.media.duration.num_seconds(),
            })
        });
        (advanced, q.is_playing(), next)
    };
    if advanced {
        sessions::persist_for(&state, which.session.as_deref()).await;
    }
    Ok(Json(serde_json::json!({
        "advanced": advanced,
        "playing": playing,
        "next": next,
    })))
}

/// POST /api/queue/diag — #105: the VOD player's self-diagnostics land in
/// the server journal, so field reproductions carry the client's story
/// without anyone reading a browser console. Body is length-capped, and
/// each client address is rate-limited (#119): lines over the limit get
/// 429 and are counted, not logged.
#[derive(Deserialize)]
pub struct DiagRequest {
    pub msg: String,
}

/// #119: diag lines one client may log. A healthy player narrates a few
/// lines per minute with short runs around a recovery; a runaway one sent 25
/// lines a second.
const DIAG_BURST: f64 = 30.0;
const DIAG_PER_SEC: f64 = 2.0;
/// Clients tracked at once; idle ones are forgotten when the table fills.
const DIAG_CLIENT_CAP: usize = 256;
const DIAG_CLIENT_IDLE: std::time::Duration = std::time::Duration::from_secs(60);
/// Least time between two "dropped" notices for one client.
const DIAG_NOTICE_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

struct DiagBudget {
    tokens: f64,
    at: std::time::Instant,
    dropped: u64,
    noticed: Option<std::time::Instant>,
}

/// Token bucket per client address for POST /api/queue/diag.
#[derive(Default)]
struct DiagLimiter {
    clients: std::collections::HashMap<std::net::IpAddr, DiagBudget>,
}

#[derive(Debug, PartialEq)]
enum DiagVerdict {
    /// Log the line. `dropped` is the count to report as dropped since the
    /// last notice, 0 for nothing to report.
    Log {
        dropped: u64,
    },
    Drop,
}

impl DiagLimiter {
    fn check(&mut self, ip: std::net::IpAddr, now: std::time::Instant) -> DiagVerdict {
        if !self.clients.contains_key(&ip) && self.clients.len() >= DIAG_CLIENT_CAP {
            self.clients
                .retain(|_, b| now.duration_since(b.at) < DIAG_CLIENT_IDLE);
            if self.clients.len() >= DIAG_CLIENT_CAP {
                return DiagVerdict::Drop;
            }
        }
        let b = self.clients.entry(ip).or_insert(DiagBudget {
            tokens: DIAG_BURST,
            at: now,
            dropped: 0,
            noticed: None,
        });
        let refill = now.duration_since(b.at).as_secs_f64() * DIAG_PER_SEC;
        b.tokens = (b.tokens + refill).min(DIAG_BURST);
        b.at = now;
        if b.tokens < 1.0 {
            b.dropped += 1;
            return DiagVerdict::Drop;
        }
        b.tokens -= 1.0;
        let due = b
            .noticed
            .is_none_or(|at| now.duration_since(at) >= DIAG_NOTICE_EVERY);
        if b.dropped > 0 && due {
            b.noticed = Some(now);
            return DiagVerdict::Log {
                dropped: std::mem::take(&mut b.dropped),
            };
        }
        DiagVerdict::Log { dropped: 0 }
    }
}

static DIAG_LIMITER: std::sync::LazyLock<std::sync::Mutex<DiagLimiter>> =
    std::sync::LazyLock::new(Default::default);

pub async fn diag(
    axum::extract::ConnectInfo(addr): axum::extract::ConnectInfo<std::net::SocketAddr>,
    Json(req): Json<DiagRequest>,
) -> axum::http::StatusCode {
    let verdict = DIAG_LIMITER
        .lock()
        .unwrap()
        .check(addr.ip(), std::time::Instant::now());
    match verdict {
        DiagVerdict::Drop => return axum::http::StatusCode::TOO_MANY_REQUESTS,
        DiagVerdict::Log { dropped } if dropped > 0 => tracing::warn!(
            "[vod-client] {} went over its diag rate limit: {} line(s) dropped",
            addr.ip(),
            dropped
        ),
        DiagVerdict::Log { .. } => {}
    }
    let msg: String = req.msg.chars().take(400).collect();
    tracing::info!("[vod-client] {}", msg);
    axum::http::StatusCode::NO_CONTENT
}

#[derive(Deserialize)]
pub struct SeekRequest {
    /// Where the driver's player now is in the first item, in seconds.
    pub offset_seconds: f64,
}

/// POST /api/queue/seek — #120: the driver's player says where it is in the
/// first item, after a seek or as a correction, so that the position the
/// server gives to followers is the driver's and not a guess from the clock.
pub async fn seek(
    State(state): State<AppState>,
    Query(which): Query<SessionParam>,
    Json(req): Json<SeekRequest>,
) -> StatusCode {
    let Ok(queue) = queue_of(&state, &which).await else {
        return StatusCode::NOT_FOUND;
    };
    if let Err(refused) = may_change(&state, &which).await {
        return refused;
    }
    if !req.offset_seconds.is_finite() {
        return StatusCode::BAD_REQUEST;
    }
    queue.write().await.seek(
        chrono::Duration::milliseconds((req.offset_seconds.max(0.0) * 1000.0) as i64),
        Utc::now(),
    );
    sessions::persist_for(&state, which.session.as_deref()).await;
    StatusCode::NO_CONTENT
}

/// POST /api/queue/pause — freeze playback, retaining the head's position.
pub async fn pause(
    State(state): State<AppState>,
    Query(which): Query<SessionParam>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let queue = queue_of(&state, &which).await?;
    may_change(&state, &which).await?;
    queue.write().await.pause(Utc::now());
    sessions::persist_for(&state, which.session.as_deref()).await;
    Ok(Json(serde_json::json!({ "playing": false })))
}

/// POST /api/queue — enqueue an indexed media item
pub async fn enqueue(
    State(state): State<AppState>,
    Query(which): Query<SessionParam>,
    Json(req): Json<EnqueueRequest>,
) -> Result<Json<EnqueueResponse>, StatusCode> {
    let queue = queue_of(&state, &which).await?;
    may_change(&state, &which).await?;
    let media = state
        .db
        .get_media(&MediaId::new(&req.media_id))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;

    let uid = queue.write().await.enqueue(media);
    sessions::persist_for(&state, which.session.as_deref()).await;
    Ok(Json(EnqueueResponse { uid }))
}

/// POST /api/queue/files — enqueue browsed media files by path.
///
/// Works for media that is not in the indexed DB (e.g. a movies dir): each
/// path is confined to a browse root, then probed with ffprobe for its
/// duration. Files that fail any check are reported in `failed`, not fatal.
pub async fn enqueue_files(
    State(state): State<AppState>,
    Query(which): Query<SessionParam>,
    Json(req): Json<EnqueueFilesRequest>,
) -> Result<Json<EnqueueFilesResponse>, StatusCode> {
    let queue = queue_of(&state, &which).await?;
    may_change(&state, &which).await?;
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
        let uid = queue.write().await.enqueue(item);
        uids.push(uid);
    }
    if !uids.is_empty() {
        sessions::persist_for(&state, which.session.as_deref()).await;
    }

    Ok(Json(EnqueueFilesResponse { uids, failed }))
}

/// PUT /api/queue/order — reorder the pending items to the given uid order
pub async fn reorder(
    State(state): State<AppState>,
    Query(which): Query<SessionParam>,
    Json(req): Json<ReorderRequest>,
) -> StatusCode {
    let Ok(queue) = queue_of(&state, &which).await else {
        return StatusCode::NOT_FOUND;
    };
    if let Err(refused) = may_change(&state, &which).await {
        return refused;
    }
    queue.write().await.set_pending_order(&req.order);
    sessions::persist_for(&state, which.session.as_deref()).await;
    StatusCode::NO_CONTENT
}

/// DELETE /api/queue/:uid — remove an item (removing the playing item skips it)
pub async fn remove(
    State(state): State<AppState>,
    Path(uid): Path<u64>,
    Query(which): Query<SessionParam>,
) -> StatusCode {
    let Ok(queue) = queue_of(&state, &which).await else {
        return StatusCode::NOT_FOUND;
    };
    if let Err(refused) = may_change(&state, &which).await {
        return refused;
    }
    let removed = queue.write().await.remove(uid, Utc::now());
    if removed {
        sessions::persist_for(&state, which.session.as_deref()).await;
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_FOUND
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};
    use std::time::{Duration, Instant};

    fn ip(n: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(192, 0, 2, n))
    }

    #[test]
    fn test_diag_limit_allows_a_burst_then_drops() {
        let mut lim = DiagLimiter::default();
        let t0 = Instant::now();
        for _ in 0..DIAG_BURST as usize {
            assert_eq!(lim.check(ip(1), t0), DiagVerdict::Log { dropped: 0 });
        }
        assert_eq!(lim.check(ip(1), t0), DiagVerdict::Drop);
        // Another client has its own budget.
        assert_eq!(lim.check(ip(2), t0), DiagVerdict::Log { dropped: 0 });
    }

    #[test]
    fn test_diag_limit_refills_and_reports_drops_once_per_notice_window() {
        let mut lim = DiagLimiter::default();
        let t0 = Instant::now();
        for _ in 0..DIAG_BURST as usize {
            lim.check(ip(1), t0);
        }
        for _ in 0..5 {
            assert_eq!(lim.check(ip(1), t0), DiagVerdict::Drop);
        }
        // One second refills DIAG_PER_SEC lines; the first reports the drops.
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(lim.check(ip(1), t1), DiagVerdict::Log { dropped: 5 });
        assert_eq!(lim.check(ip(1), t1), DiagVerdict::Log { dropped: 0 });
        assert_eq!(lim.check(ip(1), t1), DiagVerdict::Drop);
        // Still over the limit a second later: logged, but no second notice
        // inside the window.
        let t2 = t1 + Duration::from_secs(1);
        assert_eq!(lim.check(ip(1), t2), DiagVerdict::Log { dropped: 0 });
        // Past the window the held count is reported.
        let t3 = t1 + DIAG_NOTICE_EVERY;
        assert_eq!(lim.check(ip(1), t3), DiagVerdict::Log { dropped: 1 });
    }

    #[test]
    fn test_diag_limit_sustains_only_its_refill_rate() {
        // 25 lines a second for a minute, as in the field report: what gets
        // logged is the burst plus the refill, never the flood.
        let mut lim = DiagLimiter::default();
        let t0 = Instant::now();
        let mut logged = 0u32;
        for i in 0..(25 * 60) {
            let now = t0 + Duration::from_millis(40 * i);
            if matches!(lim.check(ip(1), now), DiagVerdict::Log { .. }) {
                logged += 1;
            }
        }
        let ceiling = (DIAG_BURST + DIAG_PER_SEC * 60.0) as u32;
        assert!(logged <= ceiling, "logged {logged}, ceiling {ceiling}");
        assert!(logged >= ceiling - 2, "logged {logged}, ceiling {ceiling}");
    }

    #[test]
    fn test_diag_limit_forgets_idle_clients_when_full() {
        let mut lim = DiagLimiter::default();
        let t0 = Instant::now();
        for n in 0..DIAG_CLIENT_CAP {
            let addr = IpAddr::V4(Ipv4Addr::new(198, 51, (n / 256) as u8, (n % 256) as u8));
            lim.check(addr, t0);
        }
        // Full, nobody idle yet: a new client is refused.
        assert_eq!(lim.check(ip(1), t0), DiagVerdict::Drop);
        // Once the others have idled out, it gets a budget.
        let later = t0 + DIAG_CLIENT_IDLE + Duration::from_secs(1);
        assert_eq!(lim.check(ip(1), later), DiagVerdict::Log { dropped: 0 });
        assert_eq!(lim.clients.len(), 1);
    }
}
