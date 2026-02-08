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
                    let start_time =
                        DateTime::parse_from_rfc3339(start_str).ok()?.with_timezone(&Utc);
                    let end_time =
                        DateTime::parse_from_rfc3339(end_str).ok()?.with_timezone(&Utc);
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
    let duration_seconds = media
        .as_ref()
        .map(|m| m.duration_seconds)
        .unwrap_or(0.0);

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
