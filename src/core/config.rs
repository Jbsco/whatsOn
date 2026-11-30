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
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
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
    /// Preferred audio track language for the ad-hoc playlist queue (the
    /// queue is not a configured channel, so it needs its own defaults).
    /// Falls back to the first audio track when absent from the media.
    #[serde(default)]
    pub queue_audio_language: Option<String>,
    /// Subtitle language burned in for queue playback (None = no subtitles;
    /// gracefully ignored when the media lacks a matching track).
    #[serde(default)]
    pub queue_subtitle_language: Option<String>,
    /// #66: OPTIONAL management-network fence for the mutating API surface
    /// (config API, apply, schedule refresh, queue mutations). This is a
    /// network-reachability fence, NOT an identity mechanism — account auth
    /// (#70) is the preferred enforcement for this deployment, where
    /// self-auth and admin clients share the same local networks. Empty
    /// (the default) = fence off. Set here via deployment YAML; exposed to
    /// admin accounts under #70's admin-only config surface. Entries are
    /// CIDRs or bare-IP host routes, e.g. ["192.168.1.0/24", "10.8.0.5"].
    /// Loopback always passes; watch endpoints are never fenced.
    #[serde(default)]
    pub management_networks: Vec<String>,
    /// Weather on the guide page (#305). Absent or disabled, the server
    /// contacts no weather service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather: Option<WeatherSettings>,
    /// How many encodes this server should run at once (#324). Absent, the
    /// built-in encoder slots apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcode: Option<TranscodeSettings>,
}

/// What an operator asks of the transcoder (#324).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscodeSettings {
    /// Hardware encodes wanted at once: absent, 2. The server tests itself
    /// for this number and never starts more on the hardware encoder. Some
    /// GPU drivers fail or crash past their session limit, so going higher
    /// is for an operator to decide. Read from `hardware_most` too, its
    /// name before #338.
    #[serde(
        default,
        alias = "hardware_most",
        skip_serializing_if = "Option::is_none"
    )]
    pub hardware: Option<u32>,
    /// Software encodes wanted at once: absent, 3. Read from `streams` too,
    /// which before #338 was a count of both kinds.
    #[serde(default, alias = "streams", skip_serializing_if = "Option::is_none")]
    pub software: Option<u32>,
    /// One encode for every viewer of a channel (#121). Viewers who pick
    /// another audio track, other subtitles or another height still get an
    /// encode of their own. On unless set to false (#327).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub share_channel_encodes: bool,
}

impl Default for TranscodeSettings {
    fn default() -> Self {
        Self {
            hardware: None,
            software: None,
            share_channel_encodes: true,
        }
    }
}

impl TranscodeSettings {
    /// Whether viewers of one channel share an encode. A configuration with
    /// no `transcode` section shares.
    pub fn shares(settings: Option<&Self>) -> bool {
        settings.is_none_or(|t| t.share_channel_encodes)
    }
}

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// Where and how the guide page's weather is read (#305).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeatherSettings {
    #[serde(default)]
    pub enabled: bool,
    /// Place name shown with the reading. With no coordinates set, the
    /// server looks this name up when it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latitude: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
    #[serde(default)]
    pub units: TemperatureUnits,
    /// Open-Meteo's forecast API, or a self-hosted one.
    #[serde(
        default = "default_weather_endpoint",
        skip_serializing_if = "is_default_weather_endpoint"
    )]
    pub endpoint: String,
    /// Open-Meteo's geocoding API, which finds a place by name.
    #[serde(
        default = "default_geocoding_endpoint",
        skip_serializing_if = "is_default_geocoding_endpoint"
    )]
    pub geocoding_endpoint: String,
    /// Minutes between readings.
    #[serde(
        default = "default_weather_refresh",
        skip_serializing_if = "is_default_weather_refresh"
    )]
    pub refresh_minutes: u32,
}

/// Fewest minutes between readings that the server accepts.
pub const WEATHER_REFRESH_FLOOR: u32 = 5;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TemperatureUnits {
    #[default]
    Celsius,
    Fahrenheit,
}

impl Default for WeatherSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            location: None,
            latitude: None,
            longitude: None,
            units: TemperatureUnits::default(),
            endpoint: default_weather_endpoint(),
            geocoding_endpoint: default_geocoding_endpoint(),
            refresh_minutes: default_weather_refresh(),
        }
    }
}

impl WeatherSettings {
    /// Coordinates, when both are set.
    pub fn coordinates(&self) -> Option<(f64, f64)> {
        self.latitude.zip(self.longitude)
    }

    /// Place name, when one is set and not blank.
    pub fn place_name(&self) -> Option<&str> {
        self.location
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Why these settings cannot give a reading, in words for a person.
    /// None when they can, and when weather is off.
    pub fn problem(&self) -> Option<String> {
        if !self.enabled {
            return None;
        }
        if self.refresh_minutes < WEATHER_REFRESH_FLOOR {
            return Some(format!(
                "weather refresh_minutes is {}, and the least is {WEATHER_REFRESH_FLOOR}",
                self.refresh_minutes
            ));
        }
        match (self.latitude, self.longitude) {
            (Some(lat), Some(lon)) => {
                if !(-90.0..=90.0).contains(&lat) {
                    return Some(format!("weather latitude {lat} is outside -90 to 90"));
                }
                if !(-180.0..=180.0).contains(&lon) {
                    return Some(format!("weather longitude {lon} is outside -180 to 180"));
                }
                None
            }
            (None, None) if self.place_name().is_some() => None,
            (None, None) => {
                Some("weather is enabled without a location or coordinates".to_string())
            }
            _ => Some("weather needs latitude and longitude together".to_string()),
        }
    }
}

fn default_weather_endpoint() -> String {
    "https://api.open-meteo.com".to_string()
}

fn is_default_weather_endpoint(s: &str) -> bool {
    s == default_weather_endpoint()
}

fn default_geocoding_endpoint() -> String {
    "https://geocoding-api.open-meteo.com".to_string()
}

fn is_default_geocoding_endpoint(s: &str) -> bool {
    s == default_geocoding_endpoint()
}

fn default_weather_refresh() -> u32 {
    15
}

fn is_default_weather_refresh(minutes: &u32) -> bool {
    *minutes == default_weather_refresh()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            database_path: default_db_path(),
            log_level: default_log_level(),
            time_sync: true,
            ntp_server: default_ntp_server(),
            check_interval: default_check_interval(),
            queue_audio_language: None,
            queue_subtitle_language: None,
            management_networks: Vec::new(),
            weather: None,
            transcode: None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl AppSettings {
    /// Where this process keeps its database: `database_path`, with a
    /// leading `~` read as the home directory. A database directory that
    /// already exists under a directory literally named `~` stays in use.
    pub fn resolved_database_path(&self) -> PathBuf {
        resolve_home(&self.database_path, dirs::home_dir().as_deref(), |p| {
            p.exists()
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_home(path: &Path, home: Option<&Path>, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let in_use = path.parent().is_some_and(&exists);
    match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) if !in_use => home.join(rest),
        _ => path.to_path_buf(),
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
        Self::from_yaml_str(&content)
    }

    /// Parse configuration from a YAML string. Parse failures are augmented
    /// with a hint when the file contains tab characters — the most common
    /// hand-edit error, since YAML forbids tabs as indentation.
    pub fn from_yaml_str(content: &str) -> crate::Result<Self> {
        let parsed: Result<Self, _> = serde_yaml::from_str(content);
        parsed.map(|mut c| {
            // #92: heal legacy baked pattern lists to current defaults so
            // newly supported extensions reach existing configs.
            for ch in &mut c.channels {
                for src in &mut ch.media_sources {
                    src.normalize_patterns();
                }
            }
            c
        }).map_err(|e| {
            let mut msg = format!("Failed to parse config: {}", e);
            let tab_lines: Vec<usize> = content
                .lines()
                .enumerate()
                .filter(|(_, l)| l.contains('\t'))
                .map(|(i, _)| i + 1)
                .collect();
            if !tab_lines.is_empty() {
                msg.push_str(&format!(
                    "\nnote: tab character(s) found on line(s) {:?} — YAML does not allow tabs for indentation; replace them with spaces",
                    tab_lines
                ));
            }
            crate::WhatsOnError::Config(msg)
        })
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
    fn test_channel_encodes_are_shared_unless_turned_off() {
        // #327
        assert!(TranscodeSettings::shares(None));
        let counts_only: TranscodeSettings = serde_yaml::from_str("hardware: 2\n").unwrap();
        assert!(TranscodeSettings::shares(Some(&counts_only)));
        let off: TranscodeSettings =
            serde_yaml::from_str("share_channel_encodes: false\n").unwrap();
        assert!(!TranscodeSettings::shares(Some(&off)));
        assert_eq!(
            serde_yaml::to_string(&off).unwrap(),
            "share_channel_encodes: false\n"
        );
        // What configurations from before #327 say is the default now, and
        // is not written again.
        let on: TranscodeSettings = serde_yaml::from_str("share_channel_encodes: true\n").unwrap();
        assert_eq!(on, TranscodeSettings::default());
        assert_eq!(serde_yaml::to_string(&on).unwrap(), "{}\n");
    }

    #[test]
    fn test_transcode_counts_read_their_older_names() {
        // #338
        let old: TranscodeSettings =
            serde_yaml::from_str("streams: 5\nhardware_most: 2\n").unwrap();
        let new = TranscodeSettings {
            hardware: Some(2),
            software: Some(5),
            ..Default::default()
        };
        assert_eq!(old, new);
        let written = serde_yaml::to_string(&old).unwrap();
        assert_eq!(written, "hardware: 2\nsoftware: 5\n");
        assert!(serde_yaml::from_str::<TranscodeSettings>("streams: 5\nencodes: 2\n").is_err());
    }

    #[test]
    fn test_weather_is_absent_by_default_and_not_written() {
        let config = AppConfig::default_with_channels(Vec::new());
        assert!(config.app.weather.is_none());
        let yaml = serde_yaml::to_string(&config).unwrap();
        assert!(!yaml.contains("weather"), "{yaml}");
    }

    #[test]
    fn test_weather_settings_read_from_yaml() {
        let config: AppConfig = serde_yaml::from_str(
            r#"
channels: []
app:
  weather:
    enabled: true
    location: "Greenwich, England"
    latitude: 51.48
    longitude: 0.0
    units: fahrenheit
"#,
        )
        .unwrap();
        let weather = config.app.weather.unwrap();
        assert!(weather.enabled);
        assert_eq!(weather.coordinates(), Some((51.48, 0.0)));
        assert_eq!(weather.place_name(), Some("Greenwich, England"));
        assert_eq!(weather.units, TemperatureUnits::Fahrenheit);
        assert_eq!(weather.endpoint, "https://api.open-meteo.com");
        assert_eq!(weather.refresh_minutes, 15);
        assert_eq!(weather.problem(), None);
        // Default endpoints stay out of a saved file.
        let yaml = serde_yaml::to_string(&weather).unwrap();
        assert!(!yaml.contains("endpoint"), "{yaml}");
        assert!(!yaml.contains("refresh_minutes"), "{yaml}");
    }

    #[test]
    fn test_weather_problem_names_what_is_missing() {
        let mut weather = WeatherSettings {
            enabled: true,
            ..WeatherSettings::default()
        };
        assert!(weather.problem().unwrap().contains("without a location"));
        weather.location = Some("  ".into());
        assert!(weather.problem().is_some());
        weather.location = Some("Greenwich".into());
        assert_eq!(weather.problem(), None);
        weather.latitude = Some(51.48);
        assert!(weather.problem().unwrap().contains("together"));
        weather.longitude = Some(200.0);
        assert!(weather.problem().unwrap().contains("longitude"));
        weather.longitude = Some(0.0);
        weather.refresh_minutes = 4;
        assert!(weather.problem().unwrap().contains("refresh_minutes"));
        weather.enabled = false;
        assert_eq!(weather.problem(), None);
    }

    #[test]
    fn test_unknown_weather_key_is_rejected() {
        let parsed: Result<AppConfig, _> = serde_yaml::from_str(
            "channels: []\napp:\n  weather:\n    enabled: true\n    city: x\n",
        );
        assert!(parsed.is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_database_path_tilde_means_home() {
        let home = Some(Path::new("/home/someone"));
        let absent = |_: &Path| false;
        let resolve = |p: &str, home| resolve_home(Path::new(p), home, absent);
        assert_eq!(
            resolve("~/.local/share/whatson/whatson.db", home),
            PathBuf::from("/home/someone/.local/share/whatson/whatson.db")
        );
        for unchanged in [
            "/var/lib/whatson/whatson.db",
            "data/whatson.db",
            "~other/whatson.db",
        ] {
            assert_eq!(resolve(unchanged, home), PathBuf::from(unchanged));
        }
        assert_eq!(resolve("~/whatson.db", None), PathBuf::from("~/whatson.db"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_database_under_literal_tilde_stays_in_use() {
        let literal = Path::new("~/.local/share/whatson/whatson.db");
        let its_directory = |p: &Path| p == Path::new("~/.local/share/whatson");
        let resolved = resolve_home(literal, Some(Path::new("/home/someone")), its_directory);
        assert_eq!(resolved, literal);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_load_heals_legacy_baked_patterns() {
        // A config saved by an older builder carries the pre-m4v default
        // pattern list baked in; loading must heal it to current defaults.
        let yaml = r#"
channels:
  - id: some-channel
    name: Some Channel
    template:
      type: marathon
      block_duration: auto
    media_sources:
      - path: /lib/shows
        patterns: ["*.mp4", "*.mkv", "*.avi", "*.mov", "*.webm"]
"#;
        let cfg = AppConfig::from_yaml_str(yaml).unwrap();
        let pats = &cfg.channels[0].media_sources[0].patterns;
        assert!(pats.contains(&"*.m4v".to_string()), "healed: {pats:?}");
    }

    #[test]
    fn test_config_builder() {
        let config = ConfigBuilder::new().with_log_level("debug").build();

        assert_eq!(config.app.log_level, "debug");
        assert!(config.channels.is_empty());
    }

    const VALID: &str = r#"
channels:
  - id: "test"
    name: "Test Channel"
    media_sources:
      - path: "/media/test"
    template:
      type: marathon
      block_duration: "auto"
"#;

    #[test]
    fn test_valid_config_parses() {
        let config = AppConfig::from_yaml_str(VALID).unwrap();
        assert_eq!(config.channels.len(), 1);
        assert_eq!(config.channels[0].id.0, "test");
    }

    #[test]
    fn test_unknown_top_level_key_rejected() {
        // "settings:" was a real-world typo for "app:" that used to pass silently
        let yaml = format!("settings:\n  database_path: \"x.db\"\n{}", VALID);
        let err = AppConfig::from_yaml_str(&yaml).unwrap_err().to_string();
        assert!(err.contains("unknown field"), "got: {}", err);
    }

    #[test]
    fn test_unknown_channel_key_rejected() {
        let yaml = VALID.replace(
            "name: \"Test Channel\"",
            "name: \"Test Channel\"\n    nmae: \"typo\"",
        );
        let err = AppConfig::from_yaml_str(&yaml).unwrap_err().to_string();
        assert!(err.contains("unknown field"), "got: {}", err);
    }

    #[test]
    fn test_tab_parse_error_includes_hint() {
        let yaml = VALID.replace("      block_duration:", "\t\t\tblock_duration:");
        let err = AppConfig::from_yaml_str(&yaml).unwrap_err().to_string();
        assert!(err.contains("tab character"), "got: {}", err);
        assert!(
            err.contains("use spaces") || err.contains("replace them with spaces"),
            "got: {}",
            err
        );
    }
}

/// Static configuration lints: conditions that parse fine but won't behave
/// the way the config author probably intended. Returns human-readable warnings.
impl AppConfig {
    /// Static config lints shared by `--check-config` and the config API
    pub fn collect_warnings(&self) -> Vec<String> {
        use crate::core::channel::ScheduleTemplate;
        use std::collections::HashSet;

        let mut warnings = Vec::new();
        let mut seen_ids: HashSet<&str> = HashSet::new();

        for channel in &self.channels {
            let id = channel.id.0.as_str();
            if !seen_ids.insert(id) {
                warnings.push(format!("duplicate channel id '{}'", id));
            }

            if channel.media_sources.is_empty() {
                warnings.push(format!("channel '{}': no media_sources configured", id));
            }
            for source in &channel.media_sources {
                if !source.path.exists() {
                    warnings.push(format!(
                        "channel '{}': media source {:?} does not exist on this host",
                        id, source.path
                    ));
                }
            }

            // Commercial pools: bumps play between programs on auto-duration
            // channels. Fixed-grid gap-filling (timed breaks) is not implemented.
            if !channel.commercial_config.pools.is_empty() {
                if channel.block_duration().is_some() {
                    warnings.push(format!(
                        "channel '{}': commercial pools only take effect with \
                         block_duration: \"auto\" (sequential scheduling) — fixed-grid \
                         break insertion is not implemented; pools are ignored and \
                         short episodes leave dead air",
                        id
                    ));
                }
                for pool in &channel.commercial_config.pools {
                    if !pool.path.exists() {
                        warnings.push(format!(
                            "channel '{}': commercial pool {:?} does not exist on this host",
                            id, pool.path
                        ));
                    }
                }
            }

            if let ScheduleTemplate::Serialized {
                block_duration,
                schedule,
                ..
            } = &channel.template
            {
                if schedule.is_empty() {
                    warnings.push(format!("channel '{}': serialized schedule has no days", id));
                }
                for (day, entries) in schedule {
                    if entries.is_empty() {
                        warnings.push(format!(
                            "channel '{}': {:?} has an empty slot list",
                            id, day
                        ));
                    } else if let Some(block) = block_duration {
                        let slots_per_day = (86_400 / block.num_seconds().max(30)) as usize;
                        if entries.len() < slots_per_day {
                            warnings.push(format!(
                                "channel '{}': {:?} fills {} of {} slots — remaining slots wrap \
                                 back to the start of the day's list",
                                id,
                                day,
                                entries.len(),
                                slots_per_day
                            ));
                        }
                    }
                }
            }
        }

        warnings
    }
}

#[cfg(test)]
mod roundtrip_tests {
    use super::*;

    #[test]
    fn test_config_yaml_roundtrip() {
        let yaml = r#"
channels:
  - id: "rt"
    name: "RT"
    template:
      type: serialized
      block_duration: "30m"
      schedule_start: "07:00"
      schedule:
        monday: ["show-a"]
    media_sources:
      - path: "/m"
        recursive: true
        exclude: ["Nope"]
    commercials:
      pools:
        - path: "/bumps"
      show_aliases:
        bthf: ["beta-team"]
  - id: "rt2"
    name: "RT2"
    template:
      type: marathon
      block_duration: "auto"
    media_sources:
      - path: "/m2"
app:
  queue_subtitle_language: "eng"
"#;
        let cfg = AppConfig::from_yaml_str(yaml).expect("initial parse");
        let out = serde_yaml::to_string(&cfg).expect("serialize");
        let back = AppConfig::from_yaml_str(&out)
            .unwrap_or_else(|e| panic!("re-parse failed: {e}\n---\n{out}"));
        assert_eq!(back.channels.len(), 2);
        assert_eq!(
            back.channels[0].block_duration(),
            Some(chrono::Duration::minutes(30))
        );
        assert_eq!(back.channels[1].block_duration(), None);
        assert_eq!(back.channels[0].media_sources[0].exclude, vec!["Nope"]);
        assert_eq!(back.app.queue_subtitle_language.as_deref(), Some("eng"));
    }
}
