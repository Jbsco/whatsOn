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
    /// Scan-time include globs. Serialized only when hand-customized:
    /// writing the defaults into every saved config froze them in time —
    /// sources carrying a baked older default silently dropped newer
    /// extensions at index time (#92, .m4v). Legacy baked lists are
    /// recognized and healed at config load.
    #[serde(
        default = "default_patterns",
        skip_serializing_if = "is_default_patterns"
    )]
    pub patterns: Vec<String>,
    /// Per-channel path narrowing: a file whose FULL PATH contains any of
    /// these strings (case-insensitive) is excluded from THIS channel's view
    /// of the source. The file stays indexed and available to other channels
    /// and the queue, e.g. exclude "Franchise Reboot" so a franchise dir's
    /// modern entries never air on a retro channel.
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl MediaSource {
    /// #92: heal a legacy baked default pattern list to the current
    /// defaults (called at config load) so newly supported extensions
    /// reach existing configs without hand edits.
    pub fn normalize_patterns(&mut self) {
        if self.patterns == legacy_default_patterns() {
            self.patterns = default_patterns();
        }
    }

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
                // Dolphin-style copies paste file:// URLs, where special
                // characters arrive percent-encoded ("[" → "%5B") — common
                // in bracketed release names. A URL is unambiguous to
                // decode; bare paths stay untouched so a literal "%5B" in
                // a real filename keeps matching.
                let decoded;
                let e = if e.len() >= 7 && e[..7].eq_ignore_ascii_case("file://") {
                    decoded = percent_decode(e);
                    decoded.as_str()
                } else {
                    e
                };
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

    /// True if `path` trips one of this source's excludes. An exclude is
    /// text found anywhere in the full path, without regard to case. With
    /// `*` (any run of characters) or `?` (any one character) in it, it is a
    /// pattern found anywhere in the path (#318).
    pub fn is_excluded(&self, path: &std::path::Path) -> bool {
        if self.exclude.is_empty() {
            return false;
        }
        let p = path.to_string_lossy().to_lowercase();
        self.exclude.iter().any(|e| {
            let e = e.to_lowercase();
            if e.contains(['*', '?']) {
                wildcard_found(&p, &e)
            } else {
                p.contains(&e)
            }
        })
    }
}

/// Whether `pattern` matches somewhere inside `text`. `*` stands for any run
/// of characters, an empty one included, and `?` for exactly one character.
fn wildcard_found(text: &str, pattern: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let mut from = 0;
    // Pieces between stars have to turn up in order. Taking each at its
    // first possible place leaves the most text for those that follow.
    for piece in pattern.split('*').filter(|piece| !piece.is_empty()) {
        let piece: Vec<char> = piece.chars().collect();
        let Some(end) = (from..=text.len().saturating_sub(piece.len()))
            .filter(|start| start + piece.len() <= text.len())
            .find(|start| {
                piece
                    .iter()
                    .zip(&text[*start..])
                    .all(|(want, have)| *want == '?' || want == have)
            })
            .map(|start| start + piece.len())
        else {
            return false;
        };
        from = end;
    }
    true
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
        "*.m4v".to_string(),
    ]
}

/// The pattern list older builder saves baked into YAML (pre-#92, no m4v).
/// Recognized as "the defaults" so loads heal it and saves stop writing it.
fn legacy_default_patterns() -> Vec<String> {
    vec![
        "*.mp4".to_string(),
        "*.mkv".to_string(),
        "*.avi".to_string(),
        "*.mov".to_string(),
        "*.webm".to_string(),
    ]
}

/// True when `patterns` is the current default set OR a legacy baked copy
/// of an older default — either way it expresses "no customization".
fn is_default_patterns(patterns: &Vec<String>) -> bool {
    *patterns == default_patterns() || *patterns == legacy_default_patterns()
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

/// Minimal %XX decoder for file:// playlist entries (no external crate).
/// Invalid or truncated sequences pass through unchanged.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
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

    #[test]
    fn test_default_patterns_include_m4v_and_skip_serialization() {
        // #92: m4v is a default; default (and legacy-default) lists are
        // not written into saved YAML, so defaults can evolve.
        assert!(default_patterns().contains(&"*.m4v".to_string()));
        assert!(is_default_patterns(&default_patterns()));
        assert!(is_default_patterns(&legacy_default_patterns()));
        assert!(!is_default_patterns(&vec!["*.mkv".to_string()]));

        let src = MediaSource::new(PathBuf::from("/lib/shows"));
        let yaml = serde_yaml::to_string(&src).unwrap();
        assert!(
            !yaml.contains("patterns"),
            "default list must not bake: {yaml}"
        );

        let mut custom = MediaSource::new(PathBuf::from("/lib/shows"));
        custom.patterns = vec!["*.mkv".to_string()];
        let yaml = serde_yaml::to_string(&custom).unwrap();
        assert!(
            yaml.contains("patterns"),
            "custom list must persist: {yaml}"
        );
    }

    #[test]
    fn test_normalize_patterns_heals_legacy_baked_default() {
        let mut src = MediaSource::new(PathBuf::from("/lib/shows"));
        src.patterns = legacy_default_patterns();
        src.normalize_patterns();
        assert_eq!(src.patterns, default_patterns());
        // A genuinely customized list is untouched
        let mut custom = MediaSource::new(PathBuf::from("/lib/shows"));
        custom.patterns = vec!["*.mkv".to_string()];
        custom.normalize_patterns();
        assert_eq!(custom.patterns, vec!["*.mkv".to_string()]);
    }

    #[test]
    fn test_percent_decode_urls() {
        assert_eq!(
            percent_decode("file:///lib/%5Bgroup%5D%20some%20show%20-%2001%20%5B1080p%5D.mkv"),
            "file:///lib/[group] some show - 01 [1080p].mkv"
        );
        // invalid / truncated sequences pass through unchanged
        assert_eq!(percent_decode("a%zz%5"), "a%zz%5");
    }

    #[test]
    fn test_playlist_file_urls_resolve_encoded_brackets() {
        let dir = std::env::temp_dir().join("whatson-m3u-decode-test");
        std::fs::create_dir_all(&dir).unwrap();
        let pl = dir.join("Curated.m3u");
        std::fs::write(
            &pl,
            "file:///mnt/lib/some show/%5Bgroup%5D some show - 01 %5B1080p%5D.mkv\n\
             file:///mnt/lib/some show/02 - plain.mkv\n\
             /mnt/lib/literal %5B stays.mkv\n",
        )
        .unwrap();
        let src = MediaSource {
            path: pl.clone(),
            recursive: true,
            patterns: Vec::new(),
            exclude: Vec::new(),
        };
        let entries = src.playlist_entries_ordered();
        assert_eq!(
            entries,
            vec![
                "[group] some show - 01 [1080p].mkv".to_string(),
                "02 - plain.mkv".to_string(),
                "literal %5b stays.mkv".to_string(),
            ]
        );
        let _ = std::fs::remove_file(&pl);
    }
    #[test]
    fn test_exclude_takes_plain_text_and_wildcards() {
        // #318
        let mut source = MediaSource::new(PathBuf::from("/media/shows"));
        let reboot = std::path::Path::new("/media/shows/Some Show Reboot/Season 01/S01E02.mkv");
        let original = std::path::Path::new("/media/shows/Some Show/Season 01/S01E02.mkv");

        source.exclude = vec!["reboot".into()];
        assert!(source.is_excluded(reboot));
        assert!(!source.is_excluded(original));

        // Any run of characters, in order, anywhere in the path.
        source.exclude = vec!["Reboot*S01E0?".into()];
        assert!(source.is_excluded(reboot));
        assert!(!source.is_excluded(original));

        // One character each, so a two-digit episode does not match "E?.".
        source.exclude = vec!["S01E?.mkv".into()];
        assert!(!source.is_excluded(reboot));
        source.exclude = vec!["S01E??.mkv".into()];
        assert!(source.is_excluded(reboot));

        // Pieces have to come in that order.
        source.exclude = vec!["Season*Reboot".into()];
        assert!(!source.is_excluded(reboot));
    }

    #[test]
    fn test_wildcard_found_edge_cases() {
        assert!(wildcard_found("abc", "*"));
        assert!(wildcard_found("abc", "a*c"));
        assert!(wildcard_found("abc", "?b?"));
        assert!(!wildcard_found("abc", "????"));
        assert!(!wildcard_found("", "?"));
        assert!(wildcard_found("aXbXc", "a*b*c"));
        assert!(!wildcard_found("acb", "a*b*c"));
    }
}
