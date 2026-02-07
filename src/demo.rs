/*******************************************************************************
 *  Demo Mode - Preview interface with mock data
 ******************************************************************************/

use crate::core::{
    channel::{Channel, CommercialConfig, CommercialPool, CommercialStrategy, ScheduleTemplate},
    config::{AppConfig, ConfigBuilder},
    media::{MediaItem, MediaMetadata, MediaSource},
    time::TimingConfig,
    types::{ChannelId, MediaId, MediaType},
};
use chrono::Duration;
use std::path::PathBuf;

/// Create demo configuration with sample channels
pub fn create_demo_config() -> AppConfig {
    ConfigBuilder::new()
        .add_channel(create_80s_anime_channel())
        .add_channel(create_90s_anime_channel())
        .add_channel(create_british_comedy_channel())
        .add_channel(create_weather_channel())
        .add_channel(create_movie_channel())
        .with_log_level("info")
        .build()
}

/// Create 80s anime demo channel
fn create_80s_anime_channel() -> Channel {
    Channel {
        id: ChannelId::new("80s-anime"),
        name: "Classic Anime Hour".to_string(),
        template: ScheduleTemplate::Serialized {
            block_duration: Duration::minutes(30),
            schedule: [
                (
                    crate::core::types::Weekday::Monday,
                    vec!["urusei-yatsura".to_string(), "lupin-iii".to_string()],
                ),
                (
                    crate::core::types::Weekday::Tuesday,
                    vec!["ranma-1-2".to_string(), "maison-ikkoku".to_string()],
                ),
                (
                    crate::core::types::Weekday::Wednesday,
                    vec!["city-hunter".to_string(), "fist-of-north-star".to_string()],
                ),
                (
                    crate::core::types::Weekday::Thursday,
                    vec!["kimagure-orange-road".to_string(), "touch".to_string()],
                ),
                (
                    crate::core::types::Weekday::Friday,
                    vec!["bubblegum-crisis".to_string(), "gunbuster".to_string()],
                ),
                (
                    crate::core::types::Weekday::Saturday,
                    vec!["project-a-ko".to_string(), "dirty-pair".to_string()],
                ),
                (
                    crate::core::types::Weekday::Sunday,
                    vec!["macross".to_string(), "patlabor".to_string()],
                ),
            ]
            .into_iter()
            .collect(),
        },
        media_sources: vec![MediaSource::new(PathBuf::from("/demo/anime/80s"))],
        commercial_config: CommercialConfig {
            strategy: CommercialStrategy::Random,
            pools: vec![CommercialPool {
                path: PathBuf::from("/demo/commercials/anime-80s"),
                weight: 1.0,
                tags: vec!["anime".to_string(), "80s".to_string()],
            }],
            ..Default::default()
        },
        timing: TimingConfig::default(),
    }
}

/// Create 90s anime demo channel
fn create_90s_anime_channel() -> Channel {
    Channel {
        id: ChannelId::new("90s-anime"),
        name: "90s Anime Block".to_string(),
        template: ScheduleTemplate::Serialized {
            block_duration: Duration::minutes(30),
            schedule: [
                (
                    crate::core::types::Weekday::Monday,
                    vec!["sailor-moon".to_string(), "dragon-ball".to_string()],
                ),
                (
                    crate::core::types::Weekday::Tuesday,
                    vec![
                        "neon-genesis-evangelion".to_string(),
                        "serial-experiments-lain".to_string(),
                    ],
                ),
                (
                    crate::core::types::Weekday::Wednesday,
                    vec!["cowboy-bebop".to_string(), "trigun".to_string()],
                ),
                (
                    crate::core::types::Weekday::Thursday,
                    vec!["berserk".to_string(), "gundam-wing".to_string()],
                ),
                (
                    crate::core::types::Weekday::Friday,
                    vec!["slayers".to_string(), "tenchi-muyo".to_string()],
                ),
                (
                    crate::core::types::Weekday::Saturday,
                    vec!["ghost-in-shell-ova".to_string(), "macross-plus".to_string()],
                ),
                (
                    crate::core::types::Weekday::Sunday,
                    vec!["perfect-blue".to_string(), "memories".to_string()],
                ),
            ]
            .into_iter()
            .collect(),
        },
        media_sources: vec![MediaSource::new(PathBuf::from("/demo/anime/90s"))],
        commercial_config: CommercialConfig::default(),
        timing: TimingConfig::default(),
    }
}

/// Create British comedy demo channel
fn create_british_comedy_channel() -> Channel {
    Channel {
        id: ChannelId::new("brit-comedy"),
        name: "British Comedy Hour".to_string(),
        template: ScheduleTemplate::Serialized {
            block_duration: Duration::minutes(30),
            schedule: [
                (
                    crate::core::types::Weekday::Monday,
                    vec!["the-it-crowd".to_string(), "peep-show".to_string()],
                ),
                (
                    crate::core::types::Weekday::Tuesday,
                    vec!["black-books".to_string(), "spaced".to_string()],
                ),
                (
                    crate::core::types::Weekday::Wednesday,
                    vec!["garth-marenghi".to_string(), "look-around-you".to_string()],
                ),
                (
                    crate::core::types::Weekday::Thursday,
                    vec!["mighty-boosh".to_string(), "nathan-barley".to_string()],
                ),
                (
                    crate::core::types::Weekday::Friday,
                    vec!["brass-eye".to_string(), "jam".to_string()],
                ),
                (
                    crate::core::types::Weekday::Saturday,
                    vec!["blackadder".to_string(), "fawlty-towers".to_string()],
                ),
                (
                    crate::core::types::Weekday::Sunday,
                    vec!["monty-python".to_string(), "the-young-ones".to_string()],
                ),
            ]
            .into_iter()
            .collect(),
        },
        media_sources: vec![MediaSource::new(PathBuf::from("/demo/tv/british"))],
        commercial_config: CommercialConfig::default(),
        timing: TimingConfig::default(),
    }
}

/// Create weather channel demo
fn create_weather_channel() -> Channel {
    Channel {
        id: ChannelId::new("weather-vibes"),
        name: "Weather Channel".to_string(),
        template: ScheduleTemplate::Marathon {
            block_duration: Duration::minutes(15),
        },
        media_sources: vec![MediaSource::new(PathBuf::from("/demo/weather-clips"))],
        commercial_config: CommercialConfig {
            strategy: CommercialStrategy::Sequential {
                pool_id: "vcr-music".to_string(),
            },
            pools: vec![CommercialPool {
                path: PathBuf::from("/demo/music/vcr-classique"),
                weight: 1.0,
                tags: vec!["music".to_string(), "ambient".to_string()],
            }],
            ..Default::default()
        },
        timing: TimingConfig::default(),
    }
}

/// Create movie channel demo
fn create_movie_channel() -> Channel {
    Channel {
        id: ChannelId::new("cult-movies"),
        name: "Cult Cinema".to_string(),
        template: ScheduleTemplate::Movies {
            min_duration: Duration::minutes(85),
            max_duration: Duration::minutes(120),
        },
        media_sources: vec![MediaSource::new(PathBuf::from("/demo/movies/cult"))],
        commercial_config: CommercialConfig::default(),
        timing: TimingConfig::default(),
    }
}

/// Create mock media items for demo
pub fn create_demo_media() -> Vec<MediaItem> {
    vec![
        create_mock_media(
            "urusei-yatsura-ep1",
            "Urusei Yatsura - Episode 1",
            Duration::minutes(24),
            "/demo/anime/80s/urusei-yatsura/ep1.mkv",
        ),
        create_mock_media(
            "lupin-iii-ep1",
            "Lupin III - Episode 1",
            Duration::minutes(24),
            "/demo/anime/80s/lupin-iii/ep1.mkv",
        ),
        create_mock_media(
            "ranma-ep1",
            "Ranma 1/2 - Episode 1",
            Duration::minutes(24),
            "/demo/anime/80s/ranma-1-2/ep1.mkv",
        ),
        create_mock_media(
            "evangelion-ep1",
            "Neon Genesis Evangelion - Episode 1",
            Duration::minutes(24),
            "/demo/anime/90s/evangelion/ep1.mkv",
        ),
        create_mock_media(
            "cowboy-bebop-ep1",
            "Cowboy Bebop - Episode 1",
            Duration::minutes(24),
            "/demo/anime/90s/cowboy-bebop/ep1.mkv",
        ),
        create_mock_media(
            "it-crowd-ep1",
            "The IT Crowd - Episode 1",
            Duration::minutes(24),
            "/demo/tv/british/it-crowd/ep1.mkv",
        ),
        create_mock_media(
            "mighty-boosh-ep1",
            "The Mighty Boosh - Episode 1",
            Duration::minutes(24),
            "/demo/tv/british/mighty-boosh/ep1.mkv",
        ),
        create_mock_media(
            "weather-day",
            "Weather - Daytime Loop",
            Duration::minutes(15),
            "/demo/weather-clips/daytime.mp4",
        ),
        create_mock_media(
            "weather-night",
            "Weather - Nighttime Loop",
            Duration::minutes(15),
            "/demo/weather-clips/nighttime.mp4",
        ),
        create_mock_media(
            "goncharov",
            "Goncharov (1973)",
            Duration::minutes(145),
            "/demo/movies/cult/goncharov.mkv",
        ),
        create_mock_media(
            "eraserhead",
            "Eraserhead",
            Duration::minutes(89),
            "/demo/movies/cult/eraserhead.mkv",
        ),
    ]
}

fn create_mock_media(id: &str, title: &str, duration: Duration, path: &str) -> MediaItem {
    let mut item = MediaItem::new(
        MediaId::new(id),
        PathBuf::from(path),
        duration,
        MediaType::Episode,
    );
    item.metadata = MediaMetadata {
        title: Some(title.to_string()),
        ..Default::default()
    };
    item
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_demo_config() {
        let config = create_demo_config();
        assert_eq!(config.channels.len(), 5);
    }

    #[test]
    fn test_demo_media() {
        let media = create_demo_media();
        assert!(!media.is_empty());
    }
}
