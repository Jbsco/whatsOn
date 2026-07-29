/*******************************************************************************
 *  Channel Types - Channel definitions and scheduling
 ******************************************************************************/

use crate::core::{
    media::MediaSource,
    time::TimingConfig,
    types::{ChannelId, Weekday},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Marathon playback ordering (#60)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarathonOrder {
    /// Follow the media_sources list order (path order within each source)
    Listed,
    /// Historical behavior: path-sorted pool, per-day rotated starting offset
    #[default]
    Rotate,
}

/// Schedule template types for different channel formats
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScheduleTemplate {
    /// Serialized shows with fixed time blocks
    Serialized {
        /// Duration of each block (e.g., "30m" or "auto")
        #[serde(with = "option_duration_serde")]
        block_duration: Option<chrono::Duration>,
        /// Wall-clock time (server local) the broadcast day is anchored to,
        /// e.g. "07:00" — slot 0 plays at this time and hours before it belong
        /// to the previous day's lineup. None keeps UTC-midnight anchoring.
        #[serde(
            default,
            with = "option_time_serde",
            skip_serializing_if = "Option::is_none"
        )]
        schedule_start: Option<chrono::NaiveTime>,
        /// Programming schedule per day
        schedule: HashMap<Weekday, Vec<String>>,
    },

    /// Marathon mode - same show sequential episodes
    Marathon {
        /// Duration of each block (e.g., "30m" or "auto")
        #[serde(with = "option_duration_serde")]
        block_duration: Option<chrono::Duration>,
        /// Playback ordering (#60). `listed` follows the media_sources list
        /// order (path order within each source); `rotate` is the historical
        /// path-sorted pool with a per-day starting offset. Defaults to
        /// `rotate` so existing configs keep their behavior on upgrade; the
        /// channel builder writes `listed` for new channels.
        #[serde(default)]
        order: MarathonOrder,
    },

    /// Movies and specials with variable length
    Movies {
        /// Minimum block duration
        #[serde(with = "duration_serde")]
        min_duration: chrono::Duration,
        /// Maximum block duration
        #[serde(with = "duration_serde")]
        max_duration: chrono::Duration,
    },
}

/// Duration serialization for config
mod duration_serde {
    use chrono::Duration;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        // Emit the same string form the deserializer accepts — a bare
        // integer round-trips into a parse error on reload.
        serializer.serialize_str(&format!("{}s", duration.num_seconds()))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Duration, D::Error>
    where
        D: Deserializer<'de>,
    {
        use serde::de::Error;

        let value = String::deserialize(deserializer)?;
        parse_duration(&value).map_err(D::Error::custom)
    }

    pub(super) fn parse_duration(s: &str) -> crate::Result<Duration> {
        let mut total_seconds = 0i64;
        let mut current_num = String::new();

        for ch in s.chars() {
            if ch.is_ascii_digit() {
                current_num.push(ch);
            } else {
                let num: i64 = current_num.parse().map_err(|_| {
                    crate::WhatsOnError::Parse(format!("Invalid duration number in: {}", s))
                })?;
                current_num.clear();

                total_seconds += match ch {
                    's' => num,
                    'm' => num * 60,
                    'h' => num * 3600,
                    'd' => num * 86400,
                    _ => {
                        return Err(crate::WhatsOnError::Parse(format!(
                            "Unknown duration unit: {}",
                            ch
                        )))
                    }
                };
            }
        }

        Ok(Duration::seconds(total_seconds))
    }
}

/// Option<Duration> serialization: "auto" → None, duration string → Some(Duration)
mod option_duration_serde {
    use chrono::Duration;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(duration: &Option<Duration>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match duration {
            None => serializer.serialize_str("auto"),
            Some(d) => serializer.serialize_str(&format!("{}s", d.num_seconds())),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<Duration>, D::Error>
    where
        D: Deserializer<'de>,
    {
        use serde::de::Error;

        let value = String::deserialize(deserializer)?;
        if value == "auto" {
            Ok(None)
        } else {
            super::duration_serde::parse_duration(&value)
                .map(Some)
                .map_err(D::Error::custom)
        }
    }
}

/// Option<NaiveTime> serialization: "HH:MM" or "HH:MM:SS" wall-clock strings
mod option_time_serde {
    use chrono::NaiveTime;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(time: &Option<NaiveTime>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match time {
            None => serializer.serialize_none(),
            Some(t) => serializer.serialize_str(&t.format("%H:%M").to_string()),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<NaiveTime>, D::Error>
    where
        D: Deserializer<'de>,
    {
        use serde::de::Error;

        let value = Option::<String>::deserialize(deserializer)?;
        match value {
            None => Ok(None),
            Some(s) => NaiveTime::parse_from_str(&s, "%H:%M")
                .or_else(|_| NaiveTime::parse_from_str(&s, "%H:%M:%S"))
                .map(Some)
                .map_err(|e| D::Error::custom(format!("Invalid schedule_start '{}': {}", s, e))),
        }
    }
}

/// A channel definition
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    pub id: ChannelId,
    pub name: String,
    pub template: ScheduleTemplate,
    pub media_sources: Vec<MediaSource>,
    /// Commercial configuration — the YAML key is `commercials`
    #[serde(default, rename = "commercials")]
    pub commercial_config: CommercialConfig,
    #[serde(default)]
    pub timing: TimingConfig,
    /// #68: content intended for mature audiences (owner ruling: an explicit
    /// per-channel tickbox — NO content-aware rating inference; filename and
    /// metadata variety make programmatic rating unreliable). Kid-mode
    /// clients hide channels carrying this flag.
    #[serde(default)]
    pub mature: bool,
    /// Preferred audio track language (ISO 639-2/3, e.g. "jpn", "eng").
    /// If the media lacks this track, falls back to the first audio track.
    #[serde(default)]
    pub audio_language: Option<String>,
    /// Preferred subtitle track language (ISO 639-2/3, e.g. "eng", "jpn").
    /// None means no subtitles. Gracefully ignored if no matching track exists.
    #[serde(default)]
    pub subtitle_language: Option<String>,
    /// Maximum transcode resolution (e.g. "1080p", "720p", "480p").
    /// When transcoding is required, video is scaled down to this height.
    /// None means no scaling (use source resolution). Ignored for copy mode.
    #[serde(default)]
    pub transcode_resolution: Option<String>,
}

impl Channel {
    pub fn new(id: ChannelId, name: impl Into<String>, template: ScheduleTemplate) -> Self {
        Self {
            id,
            name: name.into(),
            template,
            media_sources: Vec::new(),
            commercial_config: CommercialConfig::default(),
            timing: TimingConfig::default(),
            mature: false,
            audio_language: None,
            subtitle_language: None,
            transcode_resolution: None,
        }
    }

    /// Get block duration for this channel (None = auto)
    pub fn block_duration(&self) -> Option<chrono::Duration> {
        match &self.template {
            ScheduleTemplate::Serialized { block_duration, .. } => *block_duration,
            ScheduleTemplate::Marathon { block_duration, .. } => *block_duration,
            ScheduleTemplate::Movies { min_duration, .. } => Some(*min_duration),
        }
    }

    /// True for auto-duration serialized channels anchored to a broadcast-day
    /// sign-on: their generated day spans [anchor, anchor+24h) local rather
    /// than the calendar day, so pre-anchor hours belong to the PREVIOUS
    /// day's chain (the executor generates an extra day back to cover them).
    pub fn is_broadcast_day_auto(&self) -> bool {
        matches!(
            &self.template,
            ScheduleTemplate::Serialized {
                schedule_start: Some(_),
                block_duration: None,
                ..
            }
        )
    }

    /// Check if this channel accepts movies/long content
    pub fn accepts_movies(&self) -> bool {
        matches!(self.template, ScheduleTemplate::Movies { .. })
    }
}

/// Commercial/filler configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommercialConfig {
    /// Commercial strategy type
    #[serde(default)]
    pub strategy: CommercialStrategy,
    /// Commercial pools
    #[serde(default)]
    pub pools: Vec<CommercialPool>,
    /// Deduplication settings
    #[serde(default)]
    pub deduplication: DedupConfig,
    /// Show-affinity aliases for bump matching: normalized show key →
    /// extra names/acronyms that mark a bump as referencing that show
    /// (e.g. "space-ghost-coast-to-coast": ["space-ghost", "sgc2c"]).
    #[serde(default)]
    pub show_aliases: HashMap<String, Vec<String>>,
    /// Trimming settings
    #[serde(default)]
    pub trimming: TrimConfig,
}

impl Default for CommercialConfig {
    fn default() -> Self {
        Self {
            strategy: CommercialStrategy::Random,
            pools: Vec::new(),
            deduplication: DedupConfig::default(),
            show_aliases: HashMap::new(),
            trimming: TrimConfig::default(),
        }
    }
}

/// Commercial selection strategy
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CommercialStrategy {
    /// Random selection from pool
    #[default]
    Random,
    /// Weighted by pool configuration
    Weighted { weights: HashMap<String, f32> },
    /// Themed by tags
    Themed { theme_tags: Vec<String> },
    /// Sequential from specific pool
    Sequential { pool_id: String },
}

/// Commercial pool configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommercialPool {
    pub path: std::path::PathBuf,
    #[serde(default = "default_weight")]
    pub weight: f32,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_weight() -> f32 {
    1.0
}

/// Deduplication configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DedupConfig {
    /// Time window to avoid repeats (e.g., "4h")
    #[serde(with = "duration_serde", default = "default_dedup_window")]
    pub window: chrono::Duration,
    /// Maximum repeats allowed within window
    #[serde(default = "default_max_repeats")]
    pub max_repeats: u32,
}

impl Default for DedupConfig {
    fn default() -> Self {
        Self {
            window: default_dedup_window(),
            max_repeats: default_max_repeats(),
        }
    }
}

fn default_dedup_window() -> chrono::Duration {
    chrono::Duration::hours(4)
}

fn default_max_repeats() -> u32 {
    1
}

/// Trimming configuration for timing adjustments
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrimConfig {
    /// Whether trimming is enabled
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Maximum amount to trim (e.g., "30s")
    #[serde(with = "duration_serde", default = "default_max_trim")]
    pub max_trim: chrono::Duration,
}

impl Default for TrimConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_trim: default_max_trim(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_max_trim() -> chrono::Duration {
    chrono::Duration::seconds(30)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_channel_creation() {
        let channel = Channel::new(
            ChannelId::new("test-ch"),
            "Test Channel",
            ScheduleTemplate::Marathon {
                block_duration: Some(chrono::Duration::minutes(30)),
                order: MarathonOrder::default(),
            },
        );

        assert_eq!(channel.name, "Test Channel");
        assert!(!channel.accepts_movies());
    }

    #[test]
    fn test_commercials_key_parses() {
        let yaml = r#"
id: "test"
name: "Test"
media_sources:
  - path: "/media/test"
template:
  type: marathon
  block_duration: "30m"
commercials:
  strategy:
    type: themed
    theme_tags: ["anime"]
  pools:
    - path: "/media/commercials"
      tags: ["anime"]
  deduplication:
    window: "6h"
    max_repeats: 0
"#;
        let channel: Channel = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(channel.commercial_config.pools.len(), 1);
        assert!(matches!(
            channel.commercial_config.strategy,
            CommercialStrategy::Themed { .. }
        ));
        assert_eq!(channel.commercial_config.deduplication.max_repeats, 0);
    }

    #[test]
    fn test_channel_accepts_movies() {
        let channel = Channel::new(
            ChannelId::new("movie-ch"),
            "Movie Channel",
            ScheduleTemplate::Movies {
                min_duration: chrono::Duration::minutes(90),
                max_duration: chrono::Duration::minutes(180),
            },
        );

        assert!(channel.accepts_movies());
    }
}
