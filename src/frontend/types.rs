//! Shared types for frontend/backend communication
//!
//! These types are serializable and used in both server functions
//! and WebSocket messages to ensure type safety across the API.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Channel information for display
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChannelInfo {
    pub id: String,
    pub name: String,
    pub media_type: String,
    pub is_live: bool,
    /// #68: hidden on kid-mode devices
    #[serde(default)]
    pub mature: bool,
}

/// Schedule block for the Channel Guide
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScheduleBlockInfo {
    pub id: String,
    pub channel_id: String,
    pub title: String,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub duration_seconds: i64,
    pub media_type: String,
}

/// Current playback state for a channel
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlaybackState {
    pub channel_id: String,
    pub current_media: Option<MediaInfo>,
    pub position_seconds: f64,
    pub duration_seconds: f64,
    pub is_playing: bool,
    pub block_start: DateTime<Utc>,
    pub block_end: DateTime<Utc>,
}

/// Media item information
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MediaInfo {
    pub id: String,
    pub title: String,
    pub path: String,
    pub duration_seconds: f64,
    pub media_type: String,
}

/// One entry in the ad-hoc playlist queue
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QueueItemInfo {
    pub uid: u64,
    pub title: String,
    pub duration_seconds: i64,
}

/// Snapshot of the ad-hoc playlist queue
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct QueueInfo {
    pub current: Option<QueueCurrentInfo>,
    pub items: Vec<QueueItemInfo>,
    /// false = building/paused (nothing plays until started)
    #[serde(default)]
    pub playing: bool,
    /// #120: client id of whoever drives this queue's session. None when
    /// nobody is present in it, and for the queue that everyone shares.
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub driver_name: Option<String>,
    /// Clients that are in this session now.
    #[serde(default)]
    pub members: Vec<QueueMember>,
}

/// A client that is in a queue session now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QueueMember {
    pub client: String,
    pub nickname: String,
}

/// The currently-playing queue item with live offset
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QueueCurrentInfo {
    pub uid: u64,
    pub title: String,
    pub duration_seconds: i64,
    pub offset_seconds: i64,
}

/// A library item offered by the queue picker
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LibraryItemInfo {
    pub id: String,
    pub title: String,
    pub path: String,
    pub duration_seconds: i64,
}

/// One entry (folder or media file) in the server-side file browser
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowseEntryInfo {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_media: bool,
    pub size_bytes: Option<u64>,
    /// Last-modified time, seconds since the Unix epoch (files only).
    #[serde(default)]
    pub mtime: Option<u64>,
}

/// A directory listing from the browse API
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct BrowseInfo {
    /// Current directory (None while listing the roots)
    pub path: Option<String>,
    /// Parent directory, if navigating up stays within a root
    pub parent: Option<String>,
    /// Configured browse roots
    pub roots: Vec<String>,
    pub entries: Vec<BrowseEntryInfo>,
}

/// WebSocket message types for real-time updates
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WsClientMessage {
    Subscribe { channel_id: String },
    Unsubscribe { channel_id: String },
    Ping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WsServerMessage {
    PlaybackStarted {
        channel_id: String,
        media: MediaInfo,
    },
    PositionUpdated {
        channel_id: String,
        position_seconds: f64,
    },
    PlaybackPaused {
        channel_id: String,
    },
    PlaybackResumed {
        channel_id: String,
    },
    ScheduleUpdated {
        channel_id: String,
    },
    Pong,
}

/// Timeline scale options for the Channel Guide
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub enum TimelineScale {
    /// #80: phone-width span — four hours across ~300 px renders 15-min
    /// programs as unreadable slivers; two hours doubles every block.
    TwoHours,
    #[default]
    FourHours,
    EightHours,
    TwentyFourHours,
    FortyEightHours,
}

impl TimelineScale {
    pub fn duration_hours(&self) -> i64 {
        match self {
            TimelineScale::TwoHours => 2,
            TimelineScale::FourHours => 4,
            TimelineScale::EightHours => 8,
            TimelineScale::TwentyFourHours => 24,
            TimelineScale::FortyEightHours => 48,
        }
    }

    /// Tick interval for the guide's time header. Chosen so every span draws
    /// a similar tick density (≈8 labels) instead of reusing one interval
    /// that crowds short spans and starves long ones.
    pub fn tick_interval_minutes(&self) -> i64 {
        match self {
            TimelineScale::TwoHours => 15,
            TimelineScale::FourHours => 30,
            TimelineScale::EightHours => 60,
            TimelineScale::TwentyFourHours => 180,
            TimelineScale::FortyEightHours => 360,
        }
    }

    pub fn next(&self) -> Self {
        match self {
            TimelineScale::TwoHours => TimelineScale::FourHours,
            TimelineScale::FourHours => TimelineScale::EightHours,
            TimelineScale::EightHours => TimelineScale::TwentyFourHours,
            TimelineScale::TwentyFourHours => TimelineScale::FortyEightHours,
            TimelineScale::FortyEightHours => TimelineScale::TwoHours,
        }
    }
}

/// One selectable audio/subtitle track of the current media
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrackInfo {
    pub index: usize,
    pub codec: String,
    pub language: String,
    pub title: String,
    pub selected: bool,
}

/// Track listing for the media playing now on a channel
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct TracksInfo {
    pub media_title: String,
    pub audio: Vec<TrackInfo>,
    pub subtitles: Vec<TrackInfo>,
}
