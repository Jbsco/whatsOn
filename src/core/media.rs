/*******************************************************************************
 *  Media Types - Media item definitions and metadata
 ******************************************************************************/

use crate::core::types::{MediaId, MediaType};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Media metadata extracted from files
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaMetadata {
    pub title: Option<String>,
    pub episode_number: Option<u32>,
    pub season_number: Option<u32>,
    pub description: Option<String>,
    pub codec: Option<String>,
    pub resolution: Option<(u32, u32)>,
    pub frame_rate: Option<f64>,
    pub bitrate: Option<u64>,
}

impl MediaMetadata {
    pub fn new() -> Self {
        Self {
            title: None,
            episode_number: None,
            season_number: None,
            description: None,
            codec: None,
            resolution: None,
            frame_rate: None,
            bitrate: None,
        }
    }
}

impl Default for MediaMetadata {
    fn default() -> Self {
        Self::new()
    }
}

/// A media item representing a single video/audio file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: MediaId,
    pub path: PathBuf,
    pub duration: Duration,
    pub media_type: MediaType,
    pub metadata: MediaMetadata,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub last_played: Option<DateTime<Utc>>,
    #[serde(default)]
    pub play_count: u32,
}

impl MediaItem {
    pub fn new(id: MediaId, path: PathBuf, duration: Duration, media_type: MediaType) -> Self {
        Self {
            id,
            path,
            duration,
            media_type,
            metadata: MediaMetadata::new(),
            tags: Vec::new(),
            last_played: None,
            play_count: 0,
        }
    }

    /// Mark this media as played
    pub fn mark_played(&mut self) {
        self.last_played = Some(Utc::now());
        self.play_count += 1;
    }

    /// Check if this media has been played recently
    pub fn played_within(&self, window: Duration) -> bool {
        self.last_played
            .map(|t| Utc::now().signed_duration_since(t) < window)
            .unwrap_or(false)
    }

    /// Get filename for display
    pub fn display_name(&self) -> String {
        self.metadata
            .title
            .clone()
            .or_else(|| {
                self.path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| self.id.to_string())
    }

    /// Check if media matches given tags
    pub fn has_tags(&self, tags: &[String]) -> bool {
        tags.iter().all(|tag| self.tags.contains(tag))
    }
}

/// Source of media files (directory with scan configuration)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaSource {
    pub path: PathBuf,
    #[serde(default = "default_true")]
    pub recursive: bool,
    #[serde(default = "default_patterns")]
    pub patterns: Vec<String>,
    /// Per-channel path narrowing: a file whose FULL PATH contains any of
    /// these strings (case-insensitive) is excluded from THIS channel's view
    /// of the source. The file stays indexed and available to other channels
    /// and the queue — e.g. exclude "Trigun Stampede" so a franchise dir's
    /// modern entries never air on a retro channel.
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl MediaSource {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            recursive: true,
            patterns: default_patterns(),
            exclude: Vec::new(),
        }
    }

    /// True when this source is a playlist FILE (.mpcpl/.m3u/.m3u8) rather
    /// than a directory: the source's media = the files the playlist lists,
    /// matched by BASENAME against the playlist's own directory tree (MPC-HC
    /// playlists carry absolute Windows paths from the authoring machine —
    /// basenames are the portable identity).
    pub fn is_playlist(&self) -> bool {
        matches!(
            self.path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_lowercase())
                .as_deref(),
            Some("mpcpl") | Some("m3u") | Some("m3u8")
        )
    }

    /// Parse the playlist into lowercase entry basenames. Supports MPC-HC
    /// `.mpcpl` (lines `N,filename,PATH`) and `.m3u`/`.m3u8` (path lines).
    pub fn playlist_basenames(&self) -> std::collections::HashSet<String> {
        self.playlist_entries_ordered().into_iter().collect()
    }

    /// The same parse, in PLAYLIST ORDER with first-occurrence dedup — a
    /// playlist referenced as a pseudo-show (#69) airs its entries in the
    /// order the author listed them, not path order.
    pub fn playlist_entries_ordered(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return out;
        };
        let is_mpcpl = self
            .path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("mpcpl"))
            .unwrap_or(false);
        for line in text.lines() {
            let line = line.trim();
            let entry = if is_mpcpl {
                let mut parts = line.splitn(3, ',');
                match (parts.next(), parts.next(), parts.next()) {
                    (_, Some("filename"), Some(path)) => Some(path),
                    _ => None,
                }
            } else if !line.is_empty() && !line.starts_with('#') {
                Some(line)
            } else {
                None
            };
            if let Some(e) = entry {
                if let Some(base) = e.rsplit(['\\', '/']).next() {
                    if !base.is_empty() {
                        let lower = base.to_lowercase();
                        if seen.insert(lower.clone()) {
                            out.push(lower);
                        }
                    }
                }
            }
        }
        out
    }

    /// True if `path` trips one of this source's exclude strings
    pub fn is_excluded(&self, path: &std::path::Path) -> bool {
        if self.exclude.is_empty() {
            return false;
        }
        let p = path.to_string_lossy().to_lowercase();
        self.exclude.iter().any(|e| p.contains(&e.to_lowercase()))
    }
}

fn default_true() -> bool {
    true
}

fn default_patterns() -> Vec<String> {
    vec![
        "*.mp4".to_string(),
        "*.mkv".to_string(),
        "*.avi".to_string(),
        "*.mov".to_string(),
        "*.webm".to_string(),
    ]
}

/// Media pool - collection of media for specific purposes
#[derive(Debug, Clone)]
pub struct MediaPool {
    pub id: String,
    pub name: String,
    pub items: Vec<MediaItem>,
    pub media_type: Option<MediaType>,
    pub tags: Vec<String>,
}

impl MediaPool {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            items: Vec::new(),
            media_type: None,
            tags: Vec::new(),
        }
    }

    /// Add media to pool
    pub fn add(&mut self, item: MediaItem) {
        self.items.push(item);
    }

    /// Get total duration of all media in pool
    pub fn total_duration(&self) -> Duration {
        self.items
            .iter()
            .map(|item| item.duration)
            .fold(Duration::zero(), |acc, d| acc + d)
    }

    /// Filter items by type
    pub fn filter_by_type(&self, media_type: MediaType) -> Vec<&MediaItem> {
        self.items
            .iter()
            .filter(|item| item.media_type == media_type)
            .collect()
    }

    /// Get items not played recently
    pub fn unplayed_recently(&self, window: Duration) -> Vec<&MediaItem> {
        self.items
            .iter()
            .filter(|item| !item.played_within(window))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_media_item_creation() {
        let item = MediaItem::new(
            MediaId::new("test-1"),
            PathBuf::from("/media/test.mp4"),
            Duration::seconds(1800),
            MediaType::Episode,
        );

        assert_eq!(item.duration.num_seconds(), 1800);
        assert_eq!(item.media_type, MediaType::Episode);
        assert_eq!(item.play_count, 0);
    }

    #[test]
    fn test_media_item_mark_played() {
        let mut item = MediaItem::new(
            MediaId::new("test-1"),
            PathBuf::from("/media/test.mp4"),
            Duration::seconds(1800),
            MediaType::Episode,
        );

        item.mark_played();
        assert_eq!(item.play_count, 1);
        assert!(item.last_played.is_some());
    }
}
