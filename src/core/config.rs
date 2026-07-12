/*******************************************************************************
 *  Configuration - YAML config parsing and management
 ******************************************************************************/

use crate::core::channel::Channel;
use serde::{Deserialize, Serialize};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::path::PathBuf;

/// Root configuration structure
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// Application settings
    #[serde(default)]
    pub app: AppSettings,
    /// Channel definitions
    pub channels: Vec<Channel>,
    /// Global media paths
    #[serde(default)]
    pub media_paths: Vec<PathBuf>,
}

/// Application-wide settings
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    /// Database path
    #[serde(default = "default_db_path")]
    pub database_path: PathBuf,
    /// Log level
    #[serde(default = "default_log_level")]
    pub log_level: String,
    /// Time sync enabled
    #[serde(default = "default_true")]
    pub time_sync: bool,
    /// NTP server
    #[serde(default = "default_ntp_server")]
    pub ntp_server: String,
    /// Check interval for schedule updates (seconds)
    #[serde(default = "default_check_interval")]
    pub check_interval: u64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            database_path: default_db_path(),
            log_level: default_log_level(),
            time_sync: true,
            ntp_server: default_ntp_server(),
            check_interval: default_check_interval(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn default_db_path() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("whatson")
        .join("whatson.db")
}

#[cfg(target_arch = "wasm32")]
fn default_db_path() -> PathBuf {
    PathBuf::from("whatson.db")
}

fn default_log_level() -> String {
    "info".to_string()
}

fn default_ntp_server() -> String {
    "pool.ntp.org".to_string()
}

fn default_check_interval() -> u64 {
    60 // Check every minute
}

fn default_true() -> bool {
    true
}

#[cfg(not(target_arch = "wasm32"))]
impl AppConfig {
    /// Load configuration from YAML file
    pub async fn load<P: AsRef<Path>>(path: P) -> crate::Result<Self> {
        let content = tokio::fs::read_to_string(path).await?;
        let config: Self = serde_yaml::from_str(&content)
            .map_err(|e| crate::WhatsOnError::Config(format!("Failed to parse config: {}", e)))?;
        Ok(config)
    }

    /// Save configuration to YAML file
    pub async fn save<P: AsRef<Path>>(&self, path: P) -> crate::Result<()> {
        let content = serde_yaml::to_string(self).map_err(|e| {
            crate::WhatsOnError::Config(format!("Failed to serialize config: {}", e))
        })?;
        tokio::fs::write(path, content).await?;
        Ok(())
    }
}

impl AppConfig {
    /// Create default configuration
    pub fn default_with_channels(channels: Vec<Channel>) -> Self {
        Self {
            app: AppSettings::default(),
            channels,
            media_paths: Vec::new(),
        }
    }

    /// Get channel by ID
    pub fn get_channel(&self, id: &str) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id.0 == id)
    }
}

/// Configuration builder for programmatic configuration
pub struct ConfigBuilder {
    channels: Vec<Channel>,
    media_paths: Vec<PathBuf>,
    settings: AppSettings,
}

impl ConfigBuilder {
    pub fn new() -> Self {
        Self {
            channels: Vec::new(),
            media_paths: Vec::new(),
            settings: AppSettings::default(),
        }
    }

    pub fn add_channel(mut self, channel: Channel) -> Self {
        self.channels.push(channel);
        self
    }

    pub fn add_media_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.media_paths.push(path.into());
        self
    }

    pub fn with_database_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.settings.database_path = path.into();
        self
    }

    pub fn with_log_level(mut self, level: impl Into<String>) -> Self {
        self.settings.log_level = level.into();
        self
    }

    pub fn build(self) -> AppConfig {
        AppConfig {
            app: self.settings,
            channels: self.channels,
            media_paths: self.media_paths,
        }
    }
}

impl Default for ConfigBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_builder() {
        let config = ConfigBuilder::new().with_log_level("debug").build();

        assert_eq!(config.app.log_level, "debug");
        assert!(config.channels.is_empty());
    }
}
