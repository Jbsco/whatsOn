/*******************************************************************************
 *  API Handlers - REST API endpoints
 ******************************************************************************/

use axum::{
    extract::{Path, State},
    Json,
};
use chrono::Utc;
use serde::Serialize;

use crate::web::AppState;

/// Channel list response
#[derive(Serialize)]
pub struct ChannelListResponse {
    pub channels: Vec<ChannelApiInfo>,
}

#[derive(Serialize)]
pub struct ChannelApiInfo {
    pub id: String,
    pub name: String,
    pub schedule_type: String,
    pub block_duration: i64,
    /// #68: channel carries content intended for mature audiences
    pub mature: bool,
}

/// Schedule response
#[derive(Serialize)]
pub struct ScheduleResponse {
    pub channel_id: String,
    pub channel_name: String,
    pub blocks: Vec<BlockApiInfo>,
}

#[derive(Serialize)]
pub struct BlockApiInfo {
    pub id: String,
    pub start_time: String,
    pub end_time: String,
    pub duration_minutes: i64,
    pub media_title: String,
    pub media_duration: i64,
}

/// Current media response
#[derive(Serialize)]
pub struct CurrentMediaResponse {
    pub channel_id: String,
    pub current_time: String,
    pub media: Option<MediaApiInfo>,
    pub offset_seconds: Option<i64>,
}

#[derive(Serialize)]
pub struct MediaApiInfo {
    pub id: String,
    pub title: String,
    pub path: String,
    pub duration: i64,
    pub media_type: String,
}

/// Health / liveness response — includes the active client-stream count so
/// deploy tooling can avoid restarting the service mid-stream.
#[derive(Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub active_streams: usize,
    pub channels: usize,
    /// Build identity (git describe) — which release is actually running.
    pub version: &'static str,
    /// #163: indexed library size, read from the media cache so health never
    /// forces a DB load (None until the cache first fills).
    pub library_items: Option<usize>,
    /// #163: most recent index write (RFC3339).
    pub library_indexed_at: Option<String>,
}

/// Health endpoint (unauthenticated, cheap). Reports active stream sessions
/// plus the library diagnostics the home status section shows (#163).
pub async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    let library_items = state.media_cache.read().await.as_ref().map(|m| m.len());
    let library_indexed_at = state.db.latest_indexed_at().await.ok().flatten();
    Json(HealthResponse {
        status: "ok",
        active_streams: state.active_stream_count(),
        channels: state.config.channels.len(),
        version: crate::BUILD_VERSION,
        library_items,
        library_indexed_at,
    })
}

/// POST /api/schedule/refresh — regenerate schedules from a fresh DB read.
/// Called by the indexer when a re-index completes so new media applies live
/// (no restart, viewers uninterrupted). Config changes still need a restart.
pub async fn refresh_schedule(State(state): State<AppState>) -> axum::http::StatusCode {
    // #82: the indexer's post-run nudge — reload the media cache before
    // waking the executor so regeneration sees the fresh index.
    match state.refresh_media_cache().await {
        Ok(items) => tracing::info!("media cache refreshed: {} items", items.len()),
        Err(e) => tracing::warn!("media cache refresh failed: {}", e),
    }
    state.request_schedule_refresh();
    axum::http::StatusCode::NO_CONTENT
}

/// POST /api/viewing/:uid — renew a viewing lease (#186). Direct Play
/// clients heartbeat this while playing: their byte transfers complete ahead
/// of playback, so the lease is what keeps them visible to the status display
/// and the deploy viewer-guard between (and after) transfers. The web queue
/// player heartbeats it for the same reason between burst refills (#113).
/// Watch surface, ungated.
pub async fn viewing_ping(
    State(state): State<AppState>,
    axum::extract::Path(uid): axum::extract::Path<String>,
) -> axum::http::StatusCode {
    if uid.is_empty() || uid.len() > 64 {
        return axum::http::StatusCode::BAD_REQUEST;
    }
    state.renew_viewing_lease(&uid);
    axum::http::StatusCode::NO_CONTENT
}

/// DELETE /api/viewing/:uid — end a lease immediately (stop, or the slotless
/// suspend), so a parked client reads idle without waiting out the TTL.
pub async fn viewing_end(
    State(state): State<AppState>,
    axum::extract::Path(uid): axum::extract::Path<String>,
) -> axum::http::StatusCode {
    state.end_viewing_lease(&uid);
    axum::http::StatusCode::NO_CONTENT
}

/// List all channels API
pub async fn list_channels(State(state): State<AppState>) -> Json<ChannelListResponse> {
    let channels: Vec<ChannelApiInfo> = state
        .config
        .channels
        .iter()
        .map(|c| ChannelApiInfo {
            id: c.id.0.clone(),
            name: c.name.clone(),
            mature: c.mature,
            schedule_type: format!("{:?}", c.template),
            block_duration: c.block_duration().map(|d| d.num_minutes()).unwrap_or(0),
        })
        .collect();

    Json(ChannelListResponse { channels })
}

/// Get schedule for a channel API
pub async fn get_schedule(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
) -> Result<Json<ScheduleResponse>, String> {
    let channel = state
        .config
        .channels
        .iter()
        .find(|c| c.id.0 == channel_id)
        .ok_or("Channel not found")?;

    let now = Utc::now();

    // Serve the executor's cached schedule (written at generation time) —
    // regenerating here cost a full library load + day generation PER REQUEST
    // (~4.5 s on a 25k-file library; the guide makes one per channel).
    let cached = state
        .schedule_cache
        .read()
        .await
        .get(&channel_id)
        .map(|(_, b)| b.clone());

    let all_blocks = match cached {
        Some(blocks) => blocks,
        None => {
            // Cold start (#82): the executor hasn't primed this channel yet.
            // Single-flight (lock shared with the executor), then generate
            // the SAME window the executor would (incl. yesterday's chain
            // for broadcast-day channels) OFF the async workers — the
            // generation is pure CPU (~20 s observed on a serialized
            // channel over a 33k library) and running it inline on N
            // concurrent guide requests starved the whole runtime.
            let _g = state.generate_lock.lock().await;
            // A request that waited here finds the winner's entry.
            let rechecked = state
                .schedule_cache
                .read()
                .await
                .get(&channel_id)
                .map(|(_, b)| b.clone());
            match rechecked {
                Some(blocks) => blocks,
                None => {
                    let media = state.media().await.map_err(|e| e.to_string())?;
                    let channels = state.config.channels.clone();
                    let cid = channel_id.clone();
                    let (key, blocks) = tokio::task::spawn_blocking(move || {
                        crate::schedule_engine::executor::generate_schedule_window(
                            &channels,
                            (*media).clone(),
                            &cid,
                            now,
                        )
                    })
                    .await
                    .map_err(|e| format!("generation task failed: {e}"))?
                    .map_err(|e| e.to_string())?;
                    state
                        .schedule_cache
                        .write()
                        .await
                        .insert(channel_id.clone(), (key, blocks.clone()));
                    // #100: warm restarts — persist off the request path
                    let st = state.clone();
                    tokio::spawn(async move {
                        st.persist_schedule_cache().await;
                    });
                    blocks
                }
            }
        }
    };

    let blocks = all_blocks
        .into_iter()
        // Only return blocks that haven't ended yet (current + future)
        .filter(|b| b.end_time > now)
        .map(|b| BlockApiInfo {
            id: b.id.0,
            start_time: b.start_time.to_rfc3339(),
            end_time: b.end_time.to_rfc3339(),
            duration_minutes: (b.end_time - b.start_time).num_minutes(),
            media_title: b.primary_media.display_name(),
            media_duration: b.primary_media.duration.num_minutes(),
        })
        .collect();

    Ok(Json(ScheduleResponse {
        channel_id: channel.id.0.clone(),
        channel_name: channel.name.clone(),
        blocks,
    }))
}

/// Get currently playing media for a channel
pub async fn get_current_media(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
) -> Result<Json<CurrentMediaResponse>, String> {
    let _channel = state
        .config
        .channels
        .iter()
        .find(|c| c.id.0 == channel_id)
        .ok_or("Channel not found")?;

    // Query live playback state from the executor
    let now = Utc::now();
    let playback = state.get_playback_state(&channel_id).await;

    let (media, offset_seconds) = match playback {
        Some(ps) => match ps.current_block {
            Some(block) => {
                let offset = now.signed_duration_since(block.start_time).num_seconds();
                (
                    Some(MediaApiInfo {
                        id: block.primary_media.id.0.clone(),
                        title: block.primary_media.display_name(),
                        path: block.primary_media.path.to_string_lossy().to_string(),
                        duration: block.primary_media.duration.num_seconds(),
                        media_type: format!("{:?}", block.primary_media.media_type),
                    }),
                    Some(offset),
                )
            }
            None => (None, None),
        },
        None => (None, None),
    };

    Ok(Json(CurrentMediaResponse {
        channel_id,
        current_time: now.to_rfc3339(),
        media,
        offset_seconds,
    }))
}

/// Get media info by ID
pub async fn get_media_info(
    State(state): State<AppState>,
    Path(media_id): Path<String>,
) -> Result<Json<MediaApiInfo>, String> {
    use crate::core::types::MediaId;

    let media = state
        .db
        .get_media(&MediaId::new(&media_id))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Media not found")?;

    Ok(Json(MediaApiInfo {
        id: media.id.0.clone(),
        title: media.display_name(),
        path: media.path.to_string_lossy().to_string(),
        duration: media.duration.num_seconds(),
        media_type: format!("{:?}", media.media_type),
    }))
}
