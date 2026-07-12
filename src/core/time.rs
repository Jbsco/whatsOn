/*******************************************************************************
 *  Time Management - NTP sync, drift correction, time utilities
 ******************************************************************************/

use crate::core::types::TimingStrictness;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// Application time manager with sync capabilities
#[derive(Debug, Clone)]
pub struct TimeManager {
    last_sync: Option<DateTime<Utc>>,
    drift: Duration,
}

impl TimeManager {
    pub fn new() -> Self {
        Self {
            last_sync: None,
            drift: Duration::zero(),
        }
    }

    /// Get current time with drift correction
    pub fn now(&self) -> DateTime<Utc> {
        Utc::now() + self.drift
    }

    /// Sync with NTP server (placeholder for actual implementation)
    pub async fn sync_ntp(&mut self) -> crate::Result<()> {
        // TODO: Implement actual NTP sync
        // For now, just record that we attempted sync
        self.last_sync = Some(Utc::now());
        Ok(())
    }

    /// Get last sync time
    pub fn last_sync(&self) -> Option<DateTime<Utc>> {
        self.last_sync
    }

    /// Check if time is considered "in sync"
    pub fn is_synced(&self) -> bool {
        self.last_sync
            .map(|t| Utc::now().signed_duration_since(t) < Duration::hours(1))
            .unwrap_or(false)
    }
}

impl Default for TimeManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Timing configuration for schedule adjustments
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimingConfig {
    /// How strict timing should be
    #[serde(default)]
    pub strictness: TimingStrictness,

    /// Maximum time to nudge schedule (e.g., "5m")
    #[serde(with = "duration_serde", default = "default_max_nudge")]
    pub max_nudge: Duration,

    /// Whether to allow clipping media
    #[serde(default = "default_true")]
    pub allow_clip: bool,
}

impl Default for TimingConfig {
    fn default() -> Self {
        Self {
            strictness: TimingStrictness::default(),
            max_nudge: default_max_nudge(),
            allow_clip: true,
        }
    }
}

fn default_max_nudge() -> Duration {
    Duration::minutes(5)
}

fn default_true() -> bool {
    true
}

/// Duration serialization helper
mod duration_serde {
    use chrono::Duration;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        // String form so serialized configs re-load (deserializer is string-only)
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

    fn parse_duration(s: &str) -> crate::Result<Duration> {
        // Parse strings like "30m", "1h", "5m30s"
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_time_manager_creation() {
        let tm = TimeManager::new();
        assert!(tm.last_sync().is_none());
        assert!(!tm.is_synced());
    }

    #[test]
    fn test_timing_config_default() {
        let config = TimingConfig::default();
        assert_eq!(config.strictness, TimingStrictness::Moderate);
        assert!(config.allow_clip);
    }
}
