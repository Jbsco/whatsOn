/*******************************************************************************
 *  API Client for connecting to the backend
 *
 * These functions call the existing Axum REST API endpoints via HTTP
 * Works on both WASM (browser) and native (desktop) targets
 ******************************************************************************/

use crate::frontend::types::*;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::sync::OnceLock;

/// Global API base URL - set at startup from desktop config or CLI args
static API_BASE_URL: OnceLock<String> = OnceLock::new();

/// Set the API base URL at application startup
pub fn set_api_base_url(url: String) {
    let _ = API_BASE_URL.set(url);
}

/// Get the base URL for API calls
pub fn api_base_url() -> String {
    API_BASE_URL
        .get()
        .cloned()
        .unwrap_or_else(default_api_base_url)
}

/// Default API base URL: browser origin for WASM, localhost for native
fn default_api_base_url() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        // Get the browser's origin so reqwest can build absolute URLs.
        // This ensures the app works regardless of host/port.
        web_sys::window()
            .and_then(|w| w.location().origin().ok())
            .unwrap_or_else(|| "http://localhost:3000".to_string())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        "http://localhost:3000".to_string()
    }
}

/// WhatsOn API error type
#[derive(Debug, Clone)]
pub enum ApiError {
    Request(String),
    Parse(String),
    NotFound,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Request(e) => write!(f, "Request failed: {}", e),
            ApiError::Parse(e) => write!(f, "Parse error: {}", e),
            ApiError::NotFound => write!(f, "Resource not found"),
        }
    }
}

impl std::error::Error for ApiError {}

/// #66: is this client on an admin network? Fail-open in the UI — the
/// server's 403 is the boundary; a failed probe just leaves tabs visible.
pub async fn get_admin_check() -> bool {
    let client = reqwest::Client::new();
    let url = format!("{}/api/admin/check", api_base_url());
    let Ok(response) = client.get(&url).send().await else {
        return true;
    };
    let Ok(v) = response.json::<Value>().await else {
        return true;
    };
    v["admin"].as_bool().unwrap_or(true)
}

/// #305: the guide page's weather, when the server has it enabled.
pub async fn get_weather() -> Result<crate::core::weather::WeatherStatus, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/weather", api_base_url());
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!(
            "Backend returned status: {}",
            response.status()
        )));
    }
    response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))
}

/// #305: places that match a name, for the config page's weather search.
pub async fn find_places(name: &str) -> Result<Vec<crate::core::weather::Place>, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/weather/places", api_base_url());
    let response = client
        .get(&url)
        .query(&[("q", name)])
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        let status = response.status();
        let detail = response.text().await.unwrap_or_default();
        return Err(ApiError::Request(format!("{status} {detail}")));
    }
    response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))
}

/// Get all channels from the backend
pub async fn get_channels() -> Result<Vec<ChannelInfo>, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/channels", api_base_url());

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;

    if !response.status().is_success() {
        return Err(ApiError::Request(format!(
            "Backend returned status: {}",
            response.status()
        )));
    }

    let api_response: Value = response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;

    let channels: Vec<ChannelInfo> = api_response["channels"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    Some(ChannelInfo {
                        id: c["id"].as_str()?.to_string(),
                        name: c["name"].as_str()?.to_string(),
                        media_type: c["schedule_type"].as_str()?.to_string(),
                        is_live: true,
                        mature: c["mature"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(channels)
}

/// Get schedule for a specific channel
pub async fn get_schedule(channel_id: String) -> Result<Vec<ScheduleBlockInfo>, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/channels/{}/schedule", api_base_url(), channel_id);

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;

    if !response.status().is_success() {
        return Err(ApiError::Request(format!(
            "Backend returned status: {}",
            response.status()
        )));
    }

    let api_response: Value = response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;

    let blocks: Vec<ScheduleBlockInfo> = api_response["blocks"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|b| {
                    let start_str = b["start_time"].as_str()?;
                    let end_str = b["end_time"].as_str()?;
                    let start_time = DateTime::parse_from_rfc3339(start_str)
                        .ok()?
                        .with_timezone(&Utc);
                    let end_time = DateTime::parse_from_rfc3339(end_str)
                        .ok()?
                        .with_timezone(&Utc);
                    let duration_seconds = b["duration_minutes"].as_i64()? * 60;

                    Some(ScheduleBlockInfo {
                        id: b["id"].as_str()?.to_string(),
                        channel_id: channel_id.clone(),
                        title: b["media_title"].as_str()?.to_string(),
                        start_time,
                        end_time,
                        duration_seconds,
                        media_type: "episode".to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(blocks)
}

/// Get current playback state for a channel
pub async fn get_current_playback(channel_id: String) -> Result<PlaybackState, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/channels/{}/current", api_base_url(), channel_id);

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;

    if !response.status().is_success() {
        return Err(ApiError::Request(format!(
            "Backend returned status: {}",
            response.status()
        )));
    }

    let api_response: Value = response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;

    let now = Utc::now();
    let media = api_response["media"].as_object().map(|m| MediaInfo {
        id: m["id"].as_str().unwrap_or("").to_string(),
        title: m["title"].as_str().unwrap_or("Unknown").to_string(),
        path: m["path"].as_str().unwrap_or("").to_string(),
        duration_seconds: m["duration"].as_i64().unwrap_or(0) as f64,
        media_type: m["media_type"].as_str().unwrap_or("unknown").to_string(),
    });

    let offset_seconds = api_response["offset_seconds"].as_i64().unwrap_or(0) as f64;
    let duration_seconds = media.as_ref().map(|m| m.duration_seconds).unwrap_or(0.0);

    Ok(PlaybackState {
        channel_id: channel_id.clone(),
        current_media: media,
        position_seconds: offset_seconds,
        duration_seconds,
        is_playing: true,
        block_start: now - chrono::Duration::seconds(offset_seconds as i64),
        block_end: now - chrono::Duration::seconds(offset_seconds as i64)
            + chrono::Duration::seconds(duration_seconds as i64),
    })
}

/// Get channel details
pub async fn get_channel(id: String) -> Result<ChannelInfo, ApiError> {
    let channels = get_channels().await?;

    channels
        .into_iter()
        .find(|c| c.id == id)
        .ok_or(ApiError::NotFound)
}

/// Search the indexed library for the queue picker: the best matches,
/// best first, and the number of all matches
pub async fn search_library(query: String) -> Result<(Vec<LibraryItemInfo>, usize), ApiError> {
    let client = reqwest::Client::new();
    let encoded = urlencoding_lite(&query);
    let url = format!("{}/api/library?limit=200&q={}", api_base_url(), encoded);

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    let v: Value = response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;

    let items: Vec<LibraryItemInfo> = v["items"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|i| {
                    Some(LibraryItemInfo {
                        id: i["id"].as_str()?.to_string(),
                        title: i["title"].as_str()?.to_string(),
                        path: i["path"].as_str()?.to_string(),
                        duration_seconds: i["duration_seconds"].as_i64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let total = v["total_matches"]
        .as_u64()
        .map_or(items.len(), |n| n as usize);
    Ok((items, total))
}

/// #120: the session whose queue this client uses. None is the queue that
/// everyone shares.
static QUEUE_SESSION: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// #120: this client's id and nickname, once it has opened its session.
static OWN_SESSION: std::sync::RwLock<Option<(String, String)>> = std::sync::RwLock::new(None);

/// The id of the session whose queue this client uses, if it is one of a
/// client's own.
pub fn queue_session() -> Option<String> {
    QUEUE_SESSION.read().unwrap().clone()
}

pub fn set_queue_session(id: Option<String>) {
    *QUEUE_SESSION.write().unwrap() = id;
}

/// This client's own id, once it has opened its session.
pub fn own_client_id() -> Option<String> {
    OWN_SESSION
        .read()
        .unwrap()
        .as_ref()
        .map(|(id, _)| id.clone())
}

/// `url` with this client's session on it, and its own id, which says who
/// asks. Client ids hold nothing that needs escaping.
pub fn with_queue_session(url: String) -> String {
    match queue_session() {
        Some(id) => {
            let joiner = if url.contains('?') { '&' } else { '?' };
            match own_client_id() {
                Some(client) => format!("{url}{joiner}session={id}&client={client}"),
                None => format!("{url}{joiner}session={id}"),
            }
        }
        None => url,
    }
}

/// Whether this client may change the queue it is on: always on the queue
/// that everyone shares and where nobody drives, otherwise as the driver.
pub fn drives(queue: &QueueInfo) -> bool {
    match (&queue.driver, own_client_id()) {
        (Some(driver), Some(own)) => driver == &own,
        (Some(_), None) => false,
        (None, _) => true,
    }
}

/// What a client learns when it says that it is present.
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize)]
pub struct PresentInfo {
    #[serde(default)]
    pub you_drive: bool,
    #[serde(default)]
    pub driver_name: Option<String>,
    #[serde(default)]
    pub members: Vec<QueueMember>,
    #[serde(default)]
    pub sessions: Vec<SessionInfo>,
}

/// Says that this client is in `session` ("everyone" for the shared queue)
/// and learns who else is, who drives, and which sessions exist. Err(true)
/// means that the session is gone.
pub async fn present(session: &str) -> Result<PresentInfo, bool> {
    let Some((client_id, nickname)) = OWN_SESSION.read().unwrap().clone() else {
        return Err(false);
    };
    let client = reqwest::Client::new();
    let url = format!("{}/api/sessions/present", api_base_url());
    let response = client
        .post(&url)
        .json(&serde_json::json!({ "client": client_id, "nickname": nickname, "session": session }))
        .send()
        .await
        .map_err(|_| false)?;
    if response.status().as_u16() == 404 {
        return Err(true);
    }
    if !response.status().is_success() {
        return Err(false);
    }
    response.json::<PresentInfo>().await.map_err(|_| false)
}

/// The driver gives the wheel of the session this client is on to another
/// member.
pub async fn hand_off(to: &str) -> Result<(), ApiError> {
    let (Some(session), Some(client_id)) = (queue_session(), own_client_id()) else {
        return Err(ApiError::Request("not in a session".to_string()));
    };
    let client = reqwest::Client::new();
    let url = format!("{}/api/sessions/handoff", api_base_url());
    let response = client
        .post(&url)
        .json(&serde_json::json!({ "session": session, "client": client_id, "to": to }))
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    Ok(())
}

/// The driver's player says where it is in the first item, so that
/// followers are given the driver's position.
pub async fn report_position(offset_seconds: f64) -> Result<(), ApiError> {
    let client = reqwest::Client::new();
    let url = with_queue_session(format!("{}/api/queue/seek", api_base_url()));
    client
        .post(&url)
        .json(&serde_json::json!({ "offset_seconds": offset_seconds }))
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    Ok(())
}

/// A session as the server lists it.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct SessionInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub items: usize,
    #[serde(default)]
    pub playing: bool,
}

/// Opens this client's own session on the server, or renames it, and
/// answers with every session.
pub async fn open_session(client_id: &str, nickname: &str) -> Result<Vec<SessionInfo>, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/sessions", api_base_url());
    let response = client
        .post(&url)
        .json(&serde_json::json!({ "client": client_id, "nickname": nickname }))
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    *OWN_SESSION.write().unwrap() = Some((client_id.to_string(), nickname.to_string()));
    response
        .json::<Vec<SessionInfo>>()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))
}

/// Opens this client's session again after the server lost it: an empty
/// session does not outlive a server restart.
async fn reopen_own_session() -> bool {
    let own = OWN_SESSION.read().unwrap().clone();
    match own {
        Some((id, nickname)) => open_session(&id, &nickname).await.is_ok(),
        None => false,
    }
}

/// Get the current ad-hoc queue snapshot
pub async fn get_queue() -> Result<QueueInfo, ApiError> {
    let client = reqwest::Client::new();
    let url = with_queue_session(format!("{}/api/queue", api_base_url()));

    let mut response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    // #120: 404 means the server no longer has this client's session.
    if response.status().as_u16() == 404 && queue_session().is_some() && reopen_own_session().await
    {
        response = client
            .get(&url)
            .send()
            .await
            .map_err(|e| ApiError::Request(e.to_string()))?;
    }
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    let v: Value = response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;

    let current = v["current"].as_object().map(|c| QueueCurrentInfo {
        uid: c["uid"].as_u64().unwrap_or(0),
        title: c["title"].as_str().unwrap_or("").to_string(),
        duration_seconds: c["duration_seconds"].as_i64().unwrap_or(0),
        offset_seconds: c["offset_seconds"].as_i64().unwrap_or(0),
    });
    let items = v["items"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|i| {
                    Some(QueueItemInfo {
                        uid: i["uid"].as_u64()?,
                        title: i["title"].as_str()?.to_string(),
                        duration_seconds: i["duration_seconds"].as_i64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(QueueInfo {
        current,
        items,
        playing: v["playing"].as_bool().unwrap_or(false),
        driver: v["driver"].as_str().map(str::to_string),
        driver_name: v["driver_name"].as_str().map(str::to_string),
        members: serde_json::from_value(v["members"].clone()).unwrap_or_default(),
    })
}

/// Enqueue a media item by id
pub async fn enqueue_media(media_id: String) -> Result<(), ApiError> {
    let client = reqwest::Client::new();
    let url = with_queue_session(format!("{}/api/queue", api_base_url()));

    let response = client
        .post(&url)
        .json(&serde_json::json!({ "media_id": media_id }))
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    Ok(())
}

/// Remove a queued item by uid
pub async fn remove_queued(uid: u64) -> Result<(), ApiError> {
    let client = reqwest::Client::new();
    let url = with_queue_session(format!("{}/api/queue/{}", api_base_url(), uid));

    let response = client
        .delete(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    Ok(())
}

/// Reorder the pending queue items to the given uid order
pub async fn reorder_queue(order: Vec<u64>) -> Result<(), ApiError> {
    let client = reqwest::Client::new();
    let url = with_queue_session(format!("{}/api/queue/order", api_base_url()));

    let response = client
        .put(&url)
        .json(&serde_json::json!({ "order": order }))
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    Ok(())
}

/// Browse a server media directory (None → the configured roots).
pub async fn browse(path: Option<String>) -> Result<BrowseInfo, ApiError> {
    let client = reqwest::Client::new();
    let url = match path {
        Some(p) => format!(
            "{}/api/browse?path={}",
            api_base_url(),
            urlencoding_lite(&p)
        ),
        None => format!("{}/api/browse", api_base_url()),
    };
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    let v: Value = response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;

    let entries = v["entries"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    Some(BrowseEntryInfo {
                        name: e["name"].as_str()?.to_string(),
                        path: e["path"].as_str()?.to_string(),
                        is_dir: e["is_dir"].as_bool().unwrap_or(false),
                        is_media: e["is_media"].as_bool().unwrap_or(false),
                        size_bytes: e["size_bytes"].as_u64(),
                        mtime: e["mtime"].as_u64(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let roots = v["roots"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| r.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Ok(BrowseInfo {
        path: v["path"].as_str().map(String::from),
        parent: v["parent"].as_str().map(String::from),
        roots,
        entries,
    })
}

/// Enqueue browsed media files by path. Returns (enqueued, failed) counts.
pub async fn enqueue_files(paths: Vec<String>) -> Result<(usize, usize), ApiError> {
    let client = reqwest::Client::new();
    let url = with_queue_session(format!("{}/api/queue/files", api_base_url()));
    let response = client
        .post(&url)
        .json(&serde_json::json!({ "paths": paths }))
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    let v: Value = response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;
    let enqueued = v["uids"].as_array().map(|a| a.len()).unwrap_or(0);
    let failed = v["failed"].as_array().map(|a| a.len()).unwrap_or(0);
    Ok((enqueued, failed))
}

/// Audio/subtitle tracks of the media playing now on a channel
pub async fn get_tracks(channel_id: String) -> Result<TracksInfo, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/stream/{}/tracks", api_base_url(), channel_id);
    let url = if channel_id == "queue" {
        with_queue_session(url)
    } else {
        url
    };
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    let v: Value = response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;
    let parse = |arr: &Value| -> Vec<TrackInfo> {
        arr.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|t| {
                        Some(TrackInfo {
                            index: t["index"].as_u64()? as usize,
                            codec: t["codec"].as_str().unwrap_or("").to_string(),
                            language: t["language"].as_str().unwrap_or("").to_string(),
                            title: t["title"].as_str().unwrap_or("").to_string(),
                            selected: t["selected"].as_bool().unwrap_or(false),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    Ok(TracksInfo {
        media_title: v["media_title"].as_str().unwrap_or("").to_string(),
        audio: parse(&v["audio"]),
        subtitles: parse(&v["subtitles"]),
    })
}

// ── Config API (channel builder) ────────────────────────────────────────────

/// Validation/save outcome shared by the builder endpoints
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ConfigCheck {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub saved: bool,
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub restart_required: bool,
}

/// Fetch the live configuration (typed — same structs as the server)
pub async fn get_config() -> Result<crate::core::config::AppConfig, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/config", api_base_url());
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    response
        .json::<crate::core::config::AppConfig>()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))
}

/// Lint a proposed config without writing it
pub async fn validate_config(
    config: &crate::core::config::AppConfig,
) -> Result<ConfigCheck, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/config/validate", api_base_url());
    let response = client
        .post(&url)
        .json(config)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    response
        .json::<ConfigCheck>()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))
}

/// Encoder slots as the server reports them (#324).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct SlotsInfo {
    pub hardware: usize,
    pub software: usize,
    pub total: usize,
}

/// What a capacity self-test found.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct CapacityReportInfo {
    pub enough: bool,
    pub summary: String,
}

/// What GET /api/transcode/capacity answers.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct CapacityInfo {
    /// Numbers that the running configuration sets, in whatever shape the
    /// server gives them. Only whether there are any is read.
    #[serde(default)]
    pub wanted: Option<serde_json::Value>,
    pub slots: SlotsInfo,
    pub report: Option<CapacityReportInfo>,
    /// Whether that result is for the numbers that the server runs with.
    #[serde(default)]
    pub report_in_use: bool,
    #[serde(default)]
    pub testing: bool,
}

/// The server's encoder slots and its last self-test result (#324).
pub async fn get_capacity() -> Result<CapacityInfo, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/transcode/capacity", api_base_url());
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    response
        .json::<CapacityInfo>()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))
}

/// Runs the server's capacity self-test for these numbers, where one that
/// is not given is the built-in one, and answers with the result's summary
/// or with why it did not run.
pub async fn run_capacity_test(
    hardware: Option<u32>,
    software: Option<u32>,
) -> Result<String, String> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/transcode/selftest", api_base_url());
    let response = client
        .post(&url)
        .json(&serde_json::json!({ "numbers": { "hardware": hardware, "software": software } }))
        .send()
        .await
        .map_err(|e| format!("The test did not start: {e}"))?;
    if response.status().as_u16() == 409 {
        return Err(
            "The test did not run: someone is watching, or a test is already running. Try again when the server is idle."
                .to_string(),
        );
    }
    if !response.status().is_success() {
        return Err(format!(
            "The test did not run: status {}",
            response.status()
        ));
    }
    response
        .json::<CapacityReportInfo>()
        .await
        .map(|report| report.summary)
        .map_err(|e| format!("The test ran, and its answer could not be read: {e}"))
}

/// The configuration file as saved on the server, and whether it differs
/// from what the server runs (#316).
pub async fn get_saved_config() -> Result<(crate::core::config::AppConfig, bool), ApiError> {
    #[derive(serde::Deserialize)]
    struct Saved {
        config: crate::core::config::AppConfig,
        #[serde(default)]
        pending_restart: bool,
    }
    let client = reqwest::Client::new();
    let url = format!("{}/api/config/saved", api_base_url());
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    let saved = response
        .json::<Saved>()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;
    Ok((saved.config, saved.pending_restart))
}

/// Validate + write the config file on the server
pub async fn save_config(config: &crate::core::config::AppConfig) -> Result<ConfigCheck, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/config", api_base_url());
    let response = client
        .put(&url)
        .json(config)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    response
        .json::<ConfigCheck>()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))
}

/// Viewer-guarded restart so the saved config loads. Returns the message.
/// Ask the server to restart with its saved configuration. Answers
/// (restarting, viewers that kept it from restarting).
pub async fn apply_config(force: bool) -> Result<(bool, u64), ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/config/apply?force={}", api_base_url(), force);
    let response = client
        .post(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    let v: Value = response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;
    Ok((
        v["restarting"].as_bool().unwrap_or(false),
        v["active_streams"].as_u64().unwrap_or(0),
    ))
}

/// Preview how a slug resolves against the library for the given sources
pub async fn slug_preview(
    slug: String,
    media_sources: &[crate::core::media::MediaSource],
) -> Result<String, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/config/slug-preview", api_base_url());
    let response = client
        .post(&url)
        .json(&serde_json::json!({ "slug": slug, "media_sources": media_sources }))
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    let v: Value = response
        .json()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))?;
    let files = v["files"].as_u64().unwrap_or(0);
    let rank = v["rank"].as_str().unwrap_or("miss");
    let dirs: Vec<String> = v["dirs"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|d| {
                    Some(format!(
                        "{} [{}]",
                        d[0].as_str()?,
                        d[1].as_u64().unwrap_or(0)
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(if files == 0 {
        "✗ no matches".to_string()
    } else if dirs.len() > 1 {
        format!(
            "⚠ AMBIGUOUS ({} files, {}): {}",
            files,
            rank,
            dirs.join(", ")
        )
    } else {
        format!("✓ {} files ({}) → {}", files, rank, dirs.join(""))
    })
}

/// Minimal query-string encoder (spaces + a few reserved chars) — avoids
/// pulling a urlencoding crate for one call site.
fn urlencoding_lite(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Get system status
pub async fn get_system_status() -> Result<SystemStatus, ApiError> {
    let channels = get_channels().await?;

    Ok(SystemStatus {
        status: "Ready".to_string(),
        channel_count: channels.len(),
        current_time: Utc::now(),
    })
}

/// System status information
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SystemStatus {
    pub status: String,
    pub channel_count: usize,
    pub current_time: DateTime<Utc>,
}

/// #73/#39: report that the head item ended (natural end or skip) so the shared
/// queue advances. The uid makes a racing duplicate report idempotent. The
/// native client calls this on the player's end-of-file event (the web client
/// does it inline in the shell player's JS).
pub async fn advance_queue(uid: u64) -> Result<(), ApiError> {
    let client = reqwest::Client::new();
    let url = with_queue_session(format!("{}/api/queue/advance", api_base_url()));
    let response = client
        .post(&url)
        .json(&serde_json::json!({ "uid": uid }))
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    Ok(())
}

/// #186: renew this client's viewing lease. The native client heartbeats this
/// while playback is active so the server counts it as watching even when no
/// Direct Play transfer is in flight (the player caches ahead of playback).
pub async fn viewing_ping(uid: &str) -> Result<(), ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/viewing/{}", api_base_url(), uid);
    let response = client
        .post(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    Ok(())
}

/// #186: end this client's viewing lease immediately (stop or the slotless
/// suspend), so a parked client reads idle without waiting out the TTL.
pub async fn viewing_end(uid: &str) -> Result<(), ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/viewing/{}", api_base_url(), uid);
    let response = client
        .delete(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    Ok(())
}

/// A downloadable native-client artifact the server offers.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ClientDownload {
    pub filename: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub size_bytes: u64,
}

/// List the native-client artifacts the server can serve (empty = none staged).
pub async fn get_clients() -> Result<Vec<ClientDownload>, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/api/clients", api_base_url());
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    response
        .json::<Vec<ClientDownload>>()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))
}

/// Server health snapshot: liveness plus the status diagnostics the home
/// page shows (#163). The library fields are absent on older servers.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct HealthInfo {
    pub status: String,
    pub active_streams: usize,
    pub channels: usize,
    pub version: String,
    #[serde(default)]
    pub library_items: Option<usize>,
    #[serde(default)]
    pub library_indexed_at: Option<String>,
}

/// Fetch the server's health snapshot.
pub async fn get_health() -> Result<HealthInfo, ApiError> {
    let client = reqwest::Client::new();
    let url = format!("{}/health", api_base_url());
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    response
        .json::<HealthInfo>()
        .await
        .map_err(|e| ApiError::Parse(e.to_string()))
}

/// Start or pause queue playback (#59). `playing = true` anchors the clock at
/// press time; `false` freezes it, retaining the head's position.
pub async fn queue_set_playing(playing: bool) -> Result<(), ApiError> {
    let client = reqwest::Client::new();
    let ep = if playing { "start" } else { "pause" };
    let url = with_queue_session(format!("{}/api/queue/{}", api_base_url(), ep));
    let response = client
        .post(&url)
        .send()
        .await
        .map_err(|e| ApiError::Request(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ApiError::Request(format!("status: {}", response.status())));
    }
    Ok(())
}
