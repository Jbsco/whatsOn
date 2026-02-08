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
        audio_language: None,
        subtitle_language: None,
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
        audio_language: None,
        subtitle_language: None,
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
        audio_language: None,
        subtitle_language: None,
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
        audio_language: None,
        subtitle_language: None,
    }
}

/// Create movie channel demo
fn create_movie_channel() -> Channel {
    Channel {
        id: ChannelId::new("cult-movies"),
        name: "Cult Cinema".to_string(),
        template: ScheduleTemplate::Movies {
            min_duration: Duration::minutes(85),
            max_duration: Duration::minutes(150),
        },
        media_sources: vec![MediaSource::new(PathBuf::from("/demo/movies/cult"))],
        commercial_config: CommercialConfig::default(),
        timing: TimingConfig::default(),
        audio_language: None,
        subtitle_language: None,
    }
}

/// Create mock media items for demo — includes items per channel source path
#[allow(clippy::vec_init_then_push)]
pub fn create_demo_media() -> Vec<MediaItem> {
    let mut media = Vec::new();

    // ── 80s Anime: /demo/anime/80s/ ─────────────────────────
    media.push(create_mock_media(
        "urusei-yatsura-ep1",
        "Urusei Yatsura - Episode 1: I'm Lum the Invader",
        Duration::minutes(24),
        "/demo/anime/80s/urusei-yatsura/ep1.mkv",
    ));
    media.push(create_mock_media(
        "urusei-yatsura-ep2",
        "Urusei Yatsura - Episode 2: Is It the Beginning of Spring?",
        Duration::minutes(24),
        "/demo/anime/80s/urusei-yatsura/ep2.mkv",
    ));
    media.push(create_mock_media(
        "urusei-yatsura-ep3",
        "Urusei Yatsura - Episode 3: Mail from Space",
        Duration::minutes(24),
        "/demo/anime/80s/urusei-yatsura/ep3.mkv",
    ));
    media.push(create_mock_media(
        "lupin-iii-ep1",
        "Lupin III - Episode 1: Is Lupin Burning?",
        Duration::minutes(24),
        "/demo/anime/80s/lupin-iii/ep1.mkv",
    ));
    media.push(create_mock_media(
        "lupin-iii-ep2",
        "Lupin III - Episode 2: Bloody Triangle",
        Duration::minutes(24),
        "/demo/anime/80s/lupin-iii/ep2.mkv",
    ));
    media.push(create_mock_media(
        "lupin-iii-ep3",
        "Lupin III - Episode 3: Farewell My Beloved Witch",
        Duration::minutes(24),
        "/demo/anime/80s/lupin-iii/ep3.mkv",
    ));
    media.push(create_mock_media(
        "ranma-ep1",
        "Ranma 1/2 - Episode 1: Here's Ranma",
        Duration::minutes(24),
        "/demo/anime/80s/ranma-1-2/ep1.mkv",
    ));
    media.push(create_mock_media(
        "ranma-ep2",
        "Ranma 1/2 - Episode 2: School is a Battlefield",
        Duration::minutes(24),
        "/demo/anime/80s/ranma-1-2/ep2.mkv",
    ));
    media.push(create_mock_media(
        "maison-ikkoku-ep1",
        "Maison Ikkoku - Episode 1: Kyoko-san",
        Duration::minutes(24),
        "/demo/anime/80s/maison-ikkoku/ep1.mkv",
    ));
    media.push(create_mock_media(
        "city-hunter-ep1",
        "City Hunter - Episode 1: A Dangerous Liaison",
        Duration::minutes(24),
        "/demo/anime/80s/city-hunter/ep1.mkv",
    ));
    media.push(create_mock_media(
        "fist-of-north-star-ep1",
        "Fist of the North Star - Episode 1",
        Duration::minutes(24),
        "/demo/anime/80s/fist-of-north-star/ep1.mkv",
    ));
    media.push(create_mock_media(
        "kimagure-ep1",
        "Kimagure Orange Road - Episode 1",
        Duration::minutes(24),
        "/demo/anime/80s/kimagure-orange-road/ep1.mkv",
    ));
    media.push(create_mock_media(
        "touch-ep1",
        "Touch - Episode 1",
        Duration::minutes(24),
        "/demo/anime/80s/touch/ep1.mkv",
    ));
    media.push(create_mock_media(
        "bubblegum-crisis-ep1",
        "Bubblegum Crisis - Episode 1: Tinsel City",
        Duration::minutes(45),
        "/demo/anime/80s/bubblegum-crisis/ep1.mkv",
    ));
    media.push(create_mock_media(
        "gunbuster-ep1",
        "Gunbuster - Episode 1: Please! Coach",
        Duration::minutes(30),
        "/demo/anime/80s/gunbuster/ep1.mkv",
    ));
    media.push(create_mock_media(
        "project-a-ko-ep1",
        "Project A-Ko",
        Duration::minutes(84),
        "/demo/anime/80s/project-a-ko/ep1.mkv",
    ));
    media.push(create_mock_media(
        "dirty-pair-ep1",
        "Dirty Pair - Episode 1",
        Duration::minutes(24),
        "/demo/anime/80s/dirty-pair/ep1.mkv",
    ));
    media.push(create_mock_media(
        "macross-ep1",
        "Super Dimension Fortress Macross - Episode 1",
        Duration::minutes(24),
        "/demo/anime/80s/macross/ep1.mkv",
    ));
    media.push(create_mock_media(
        "patlabor-ep1",
        "Patlabor - Episode 1",
        Duration::minutes(24),
        "/demo/anime/80s/patlabor/ep1.mkv",
    ));

    // ── 90s Anime: /demo/anime/90s/ ─────────────────────────
    media.push(create_mock_media(
        "evangelion-ep1",
        "Neon Genesis Evangelion - Episode 1: Angel Attack",
        Duration::minutes(24),
        "/demo/anime/90s/neon-genesis-evangelion/ep1.mkv",
    ));
    media.push(create_mock_media(
        "evangelion-ep2",
        "Neon Genesis Evangelion - Episode 2: Unfamiliar Ceiling",
        Duration::minutes(24),
        "/demo/anime/90s/neon-genesis-evangelion/ep2.mkv",
    ));
    media.push(create_mock_media(
        "cowboy-bebop-ep1",
        "Cowboy Bebop - Episode 1: Asteroid Blues",
        Duration::minutes(24),
        "/demo/anime/90s/cowboy-bebop/ep1.mkv",
    ));
    media.push(create_mock_media(
        "cowboy-bebop-ep2",
        "Cowboy Bebop - Episode 2: Stray Dog Strut",
        Duration::minutes(24),
        "/demo/anime/90s/cowboy-bebop/ep2.mkv",
    ));
    media.push(create_mock_media(
        "sailor-moon-ep1",
        "Sailor Moon - Episode 1: The Crybaby",
        Duration::minutes(24),
        "/demo/anime/90s/sailor-moon/ep1.mkv",
    ));
    media.push(create_mock_media(
        "sailor-moon-ep2",
        "Sailor Moon - Episode 2: Punishment Awaits",
        Duration::minutes(24),
        "/demo/anime/90s/sailor-moon/ep2.mkv",
    ));
    media.push(create_mock_media(
        "dragon-ball-ep1",
        "Dragon Ball - Episode 1: Secret of the Dragon Balls",
        Duration::minutes(24),
        "/demo/anime/90s/dragon-ball/ep1.mkv",
    ));
    media.push(create_mock_media(
        "dragon-ball-ep2",
        "Dragon Ball - Episode 2: The Emperor's Quest",
        Duration::minutes(24),
        "/demo/anime/90s/dragon-ball/ep2.mkv",
    ));
    media.push(create_mock_media(
        "lain-ep1",
        "Serial Experiments Lain - Layer 01: Weird",
        Duration::minutes(24),
        "/demo/anime/90s/serial-experiments-lain/ep1.mkv",
    ));
    media.push(create_mock_media(
        "trigun-ep1",
        "Trigun - Episode 1: The $$60 Billion Man",
        Duration::minutes(24),
        "/demo/anime/90s/trigun/ep1.mkv",
    ));
    media.push(create_mock_media(
        "berserk-ep1",
        "Berserk - Episode 1: The Black Swordsman",
        Duration::minutes(24),
        "/demo/anime/90s/berserk/ep1.mkv",
    ));
    media.push(create_mock_media(
        "gundam-wing-ep1",
        "Gundam Wing - Episode 1: The Shooting Star She Saw",
        Duration::minutes(24),
        "/demo/anime/90s/gundam-wing/ep1.mkv",
    ));
    media.push(create_mock_media(
        "slayers-ep1",
        "Slayers - Episode 1: Angry? Lina's Furious Dragon Slave!",
        Duration::minutes(24),
        "/demo/anime/90s/slayers/ep1.mkv",
    ));
    media.push(create_mock_media(
        "tenchi-muyo-ep1",
        "Tenchi Muyo - Episode 1: Ryoko Resurrected",
        Duration::minutes(24),
        "/demo/anime/90s/tenchi-muyo/ep1.mkv",
    ));
    media.push(create_mock_media(
        "gits-ova-ep1",
        "Ghost in the Shell OVA",
        Duration::minutes(82),
        "/demo/anime/90s/ghost-in-shell-ova/ep1.mkv",
    ));
    media.push(create_mock_media(
        "macross-plus-ep1",
        "Macross Plus - Episode 1",
        Duration::minutes(40),
        "/demo/anime/90s/macross-plus/ep1.mkv",
    ));
    media.push(create_mock_media(
        "perfect-blue",
        "Perfect Blue",
        Duration::minutes(81),
        "/demo/anime/90s/perfect-blue/perfect-blue.mkv",
    ));
    media.push(create_mock_media(
        "memories",
        "Memories",
        Duration::minutes(113),
        "/demo/anime/90s/memories/memories.mkv",
    ));

    // ── British Comedy: /demo/tv/british/ ───────────────────
    media.push(create_mock_media(
        "it-crowd-ep1",
        "The IT Crowd - S01E01: Yesterday's Jam",
        Duration::minutes(24),
        "/demo/tv/british/the-it-crowd/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "it-crowd-ep2",
        "The IT Crowd - S01E02: Calamity Jen",
        Duration::minutes(24),
        "/demo/tv/british/the-it-crowd/s01e02.mkv",
    ));
    media.push(create_mock_media(
        "peep-show-ep1",
        "Peep Show - S01E01: Warring Factions",
        Duration::minutes(24),
        "/demo/tv/british/peep-show/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "black-books-ep1",
        "Black Books - S01E01: Cooking the Books",
        Duration::minutes(24),
        "/demo/tv/british/black-books/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "spaced-ep1",
        "Spaced - S01E01: Beginnings",
        Duration::minutes(24),
        "/demo/tv/british/spaced/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "garth-marenghi-ep1",
        "Garth Marenghi's Darkplace - S01E01: Once Upon a Beginning",
        Duration::minutes(24),
        "/demo/tv/british/garth-marenghi/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "look-around-you-ep1",
        "Look Around You - S01E01: Maths",
        Duration::minutes(10),
        "/demo/tv/british/look-around-you/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "mighty-boosh-ep1",
        "The Mighty Boosh - S01E01: Killeroo",
        Duration::minutes(24),
        "/demo/tv/british/mighty-boosh/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "mighty-boosh-ep2",
        "The Mighty Boosh - S01E02: Mutants",
        Duration::minutes(24),
        "/demo/tv/british/mighty-boosh/s01e02.mkv",
    ));
    media.push(create_mock_media(
        "nathan-barley-ep1",
        "Nathan Barley - S01E01: Pilot",
        Duration::minutes(24),
        "/demo/tv/british/nathan-barley/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "brass-eye-ep1",
        "Brass Eye - S01E01: Animals",
        Duration::minutes(24),
        "/demo/tv/british/brass-eye/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "jam-ep1",
        "Jam - S01E01",
        Duration::minutes(24),
        "/demo/tv/british/jam/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "blackadder-ep1",
        "Blackadder - S01E01: The Foretelling",
        Duration::minutes(30),
        "/demo/tv/british/blackadder/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "fawlty-towers-ep1",
        "Fawlty Towers - S01E01: A Touch of Class",
        Duration::minutes(30),
        "/demo/tv/british/fawlty-towers/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "monty-python-ep1",
        "Monty Python - S01E01: Whither Canada?",
        Duration::minutes(30),
        "/demo/tv/british/monty-python/s01e01.mkv",
    ));
    media.push(create_mock_media(
        "young-ones-ep1",
        "The Young Ones - S01E01: Demolition",
        Duration::minutes(30),
        "/demo/tv/british/the-young-ones/s01e01.mkv",
    ));

    // ── Weather Clips: /demo/weather-clips/ ─────────────────
    media.push(create_mock_media(
        "weather-day",
        "Weather - Daytime Loop",
        Duration::minutes(15),
        "/demo/weather-clips/daytime.mp4",
    ));
    media.push(create_mock_media(
        "weather-night",
        "Weather - Nighttime Loop",
        Duration::minutes(15),
        "/demo/weather-clips/nighttime.mp4",
    ));
    media.push(create_mock_media(
        "weather-sunrise",
        "Weather - Sunrise",
        Duration::minutes(15),
        "/demo/weather-clips/sunrise.mp4",
    ));
    media.push(create_mock_media(
        "weather-sunset",
        "Weather - Sunset",
        Duration::minutes(15),
        "/demo/weather-clips/sunset.mp4",
    ));
    media.push(create_mock_media(
        "weather-rain",
        "Weather - Rainy Day",
        Duration::minutes(15),
        "/demo/weather-clips/rain.mp4",
    ));
    media.push(create_mock_media(
        "weather-storm",
        "Weather - Thunderstorm",
        Duration::minutes(15),
        "/demo/weather-clips/storm.mp4",
    ));
    media.push(create_mock_media(
        "weather-snow",
        "Weather - Snowfall",
        Duration::minutes(15),
        "/demo/weather-clips/snow.mp4",
    ));
    media.push(create_mock_media(
        "weather-fog",
        "Weather - Foggy Morning",
        Duration::minutes(15),
        "/demo/weather-clips/fog.mp4",
    ));

    // ── Cult Cinema: /demo/movies/cult/ ─────────────────────
    media.push(create_mock_media(
        "goncharov",
        "Goncharov (1973)",
        Duration::minutes(145),
        "/demo/movies/cult/goncharov.mkv",
    ));
    media.push(create_mock_media(
        "eraserhead",
        "Eraserhead",
        Duration::minutes(89),
        "/demo/movies/cult/eraserhead.mkv",
    ));
    media.push(create_mock_media(
        "el-topo",
        "El Topo",
        Duration::minutes(125),
        "/demo/movies/cult/el-topo.mkv",
    ));
    media.push(create_mock_media(
        "holy-mountain",
        "The Holy Mountain",
        Duration::minutes(114),
        "/demo/movies/cult/holy-mountain.mkv",
    ));
    media.push(create_mock_media(
        "hausu",
        "Hausu (House)",
        Duration::minutes(88),
        "/demo/movies/cult/hausu.mkv",
    ));
    media.push(create_mock_media(
        "suspiria",
        "Suspiria",
        Duration::minutes(99),
        "/demo/movies/cult/suspiria.mkv",
    ));
    media.push(create_mock_media(
        "videodrome",
        "Videodrome",
        Duration::minutes(87),
        "/demo/movies/cult/videodrome.mkv",
    ));
    media.push(create_mock_media(
        "the-wicker-man",
        "The Wicker Man",
        Duration::minutes(88),
        "/demo/movies/cult/wicker-man.mkv",
    ));

    media
}

fn create_mock_media(id: &str, title: &str, duration: Duration, path: &str) -> MediaItem {
    let media_type = if duration > Duration::minutes(60) {
        MediaType::Movie
    } else {
        MediaType::Episode
    };

    let mut item = MediaItem::new(MediaId::new(id), PathBuf::from(path), duration, media_type);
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
        // Verify we have media for each channel path
        assert!(media
            .iter()
            .any(|m| m.path.starts_with("/demo/weather-clips")));
        assert!(media
            .iter()
            .any(|m| m.path.starts_with("/demo/movies/cult")));
        assert!(media.iter().any(|m| m.path.starts_with("/demo/anime/80s")));
        assert!(media.iter().any(|m| m.path.starts_with("/demo/anime/90s")));
        assert!(media.iter().any(|m| m.path.starts_with("/demo/tv/british")));
    }

    #[test]
    fn test_demo_media_counts() {
        let media = create_demo_media();
        let weather = media
            .iter()
            .filter(|m| m.path.starts_with("/demo/weather-clips"))
            .count();
        let cult = media
            .iter()
            .filter(|m| m.path.starts_with("/demo/movies/cult"))
            .count();
        assert!(weather >= 4, "Need multiple weather clips for rotation");
        assert!(cult >= 4, "Need multiple cult movies for rotation");
    }
}
