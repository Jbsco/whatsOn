/*******************************************************************************
 *  Schedule Generator - Generate schedule blocks from templates
 ******************************************************************************/

use crate::core::{
    channel::{Channel, ScheduleTemplate},
    media::MediaItem,
    types::{BlockId, ChannelId, Weekday},
};
use chrono::{DateTime, Datelike, Duration, TimeZone, Utc};

/// A schedule block representing a time slot
#[derive(Debug, Clone)]
pub struct ScheduleBlock {
    pub id: BlockId,
    pub channel_id: ChannelId,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub primary_media: MediaItem,
    pub fill_media: Vec<MediaItem>,
}

/// Schedule generator for creating channel schedules
pub struct ScheduleGenerator {
    channels: Vec<Channel>,
    media_library: Vec<MediaItem>,
}

impl ScheduleGenerator {
    pub fn new(channels: Vec<Channel>, media_library: Vec<MediaItem>) -> Self {
        Self {
            channels,
            media_library,
        }
    }

    /// Generate 24-hour schedule for a channel starting from given time
    pub fn generate_day_schedule(
        &self,
        channel_id: &ChannelId,
        start: DateTime<Utc>,
    ) -> crate::Result<Vec<ScheduleBlock>> {
        let channel = self
            .channels
            .iter()
            .find(|c| &c.id == channel_id)
            .ok_or_else(|| crate::WhatsOnError::ChannelNotFound(channel_id.to_string()))?;

        let mut blocks = Vec::new();
        let mut current_time = start;
        let end_time = start + Duration::hours(24);
        let mut block_index = 0usize;

        while current_time < end_time {
            let block = self.generate_block(channel, current_time, block_index)?;
            current_time = block.end_time;
            blocks.push(block);
            block_index += 1;
        }

        Ok(blocks)
    }

    /// Generate a single schedule block
    fn generate_block(
        &self,
        channel: &Channel,
        start_time: DateTime<Utc>,
        block_index: usize,
    ) -> crate::Result<ScheduleBlock> {
        let is_auto = channel.block_duration().is_none();

        // Get primary media for this slot based on schedule template
        let primary_media = self.select_primary_media(channel, start_time, block_index)?;

        let actual_end = if is_auto {
            // Auto: block duration = media duration (minimum 30s to prevent infinite loops)
            let media_dur = primary_media.duration.max(Duration::seconds(30));
            start_time + media_dur
        } else {
            let block_duration = channel.block_duration().unwrap();
            let end_time = start_time + block_duration;

            // Calculate gap for fillers
            let gap = if primary_media.duration < block_duration {
                block_duration - primary_media.duration
            } else {
                Duration::zero()
            };

            // Select fill media (commercials/interstitials)
            // TODO: Integrate with GapFiller
            let _fill_gap = gap > Duration::seconds(10);

            // Adjust end_time if media extends beyond block
            if primary_media.duration > block_duration {
                start_time + primary_media.duration
            } else {
                end_time
            }
        };

        // Fill media only relevant for fixed-duration blocks (not auto)
        let fill_media = Vec::new();

        Ok(ScheduleBlock {
            id: BlockId::generate(),
            channel_id: channel.id.clone(),
            start_time,
            end_time: actual_end,
            primary_media,
            fill_media,
        })
    }

    /// Select primary media for a time slot
    fn select_primary_media(
        &self,
        channel: &Channel,
        time: DateTime<Utc>,
        block_index: usize,
    ) -> crate::Result<MediaItem> {
        let is_auto = channel.block_duration().is_none();

        match &channel.template {
            ScheduleTemplate::Serialized { schedule, .. } => {
                let weekday = Weekday::from_chrono(time.weekday());
                let day_schedule = schedule.get(&weekday).ok_or_else(|| {
                    crate::WhatsOnError::Scheduling(format!("No schedule for {:?}", weekday))
                })?;

                // Auto: use block_index directly; fixed: calculate from time
                let slot_index = if is_auto {
                    block_index
                } else {
                    self.calculate_slot_index(channel, time)
                };
                let show_name = day_schedule
                    .get(slot_index % day_schedule.len())
                    .ok_or_else(|| crate::WhatsOnError::Scheduling("Empty schedule".into()))?;

                // Find media for this show
                self.find_media_by_show(channel, show_name)
            }
            ScheduleTemplate::Marathon { .. } => {
                let slot_index = if is_auto {
                    block_index
                } else {
                    self.calculate_slot_index(channel, time)
                };
                self.find_next_episode(channel, slot_index)
            }
            ScheduleTemplate::Movies {
                min_duration,
                max_duration,
            } => {
                let slot_index = self.calculate_slot_index(channel, time);
                self.find_movie(channel, *min_duration, *max_duration, slot_index)
            }
        }
    }

    /// Calculate which time slot we're in (only valid for fixed-duration blocks)
    fn calculate_slot_index(&self, channel: &Channel, time: DateTime<Utc>) -> usize {
        let day_start = time.date_naive().and_hms_opt(0, 0, 0).unwrap();
        let seconds_since_midnight = time
            .signed_duration_since(Utc.from_local_datetime(&day_start).unwrap())
            .num_seconds();

        let block_secs = channel.block_duration().expect("calculate_slot_index called with auto block_duration").num_seconds();
        (seconds_since_midnight / block_secs) as usize
    }

    /// Filter media library to items whose path starts with one of the channel's media_sources paths
    fn channel_media(&self, channel: &Channel) -> Vec<&MediaItem> {
        self.media_library
            .iter()
            .filter(|m| {
                channel
                    .media_sources
                    .iter()
                    .any(|src| m.path.starts_with(&src.path))
            })
            .collect()
    }

    /// Find media for a specific show, filtered by channel source paths
    fn find_media_by_show(&self, channel: &Channel, show_name: &str) -> crate::Result<MediaItem> {
        let mut episodes = self.show_episodes(channel, show_name);

        if episodes.is_empty() {
            return Err(crate::WhatsOnError::MediaNotFound(show_name.into()));
        }

        episodes.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(episodes[0].clone())
    }

    /// Collect all episodes matching a show name, best match rank only.
    ///
    /// Schedule entries are slugs ("sailor-moon"); on-disk names are free-form
    /// ("Sailor Moon"). Both sides are normalized (lowercase, non-alphanumeric
    /// runs collapsed to hyphens) and compared per path component, so a slug
    /// matches its directory or file name regardless of separator style.
    ///
    /// Rank prefers exact component matches over prefixes over substrings, so
    /// "gundam" selects a "Gundam" directory over "Gundam Wing" when both exist.
    fn show_episodes(&self, channel: &Channel, show_name: &str) -> Vec<&MediaItem> {
        let slug = normalize_show_name(show_name);
        if slug.is_empty() {
            return Vec::new();
        }

        let mut best_rank = usize::MAX;
        let mut matched: Vec<(usize, &MediaItem)> = Vec::new();

        for item in self.channel_media(channel) {
            let rank = item
                .path
                .components()
                .filter_map(|c| c.as_os_str().to_str())
                .map(normalize_show_name)
                .chain(item.metadata.title.iter().map(|t| normalize_show_name(t)))
                .filter_map(|n| match_rank(&n, &slug))
                .min();

            if let Some(rank) = rank {
                best_rank = best_rank.min(rank);
                matched.push((rank, item));
            }
        }

        matched
            .into_iter()
            .filter(|(rank, _)| *rank == best_rank)
            .map(|(_, item)| item)
            .collect()
    }

    /// Find next episode for marathon mode, filtered by channel source paths
    fn find_next_episode(&self, channel: &Channel, slot_index: usize) -> crate::Result<MediaItem> {
        let candidates = self.channel_media(channel);

        if candidates.is_empty() {
            return Err(crate::WhatsOnError::MediaNotFound(format!(
                "No media for channel {}",
                channel.name
            )));
        }

        // Deterministic rotation based on slot index
        let idx = slot_index % candidates.len();
        Ok(candidates[idx].clone())
    }

    /// Find a movie within duration constraints, filtered by channel source paths
    fn find_movie(
        &self,
        channel: &Channel,
        min_duration: Duration,
        max_duration: Duration,
        slot_index: usize,
    ) -> crate::Result<MediaItem> {
        let channel_items = self.channel_media(channel);

        let candidates: Vec<_> = channel_items
            .into_iter()
            .filter(|m| m.duration >= min_duration && m.duration <= max_duration)
            .collect();

        if candidates.is_empty() {
            // Fallback: if no items match duration constraints, use any channel media
            let fallback = self.channel_media(channel);
            if fallback.is_empty() {
                return Err(crate::WhatsOnError::MediaNotFound(format!(
                    "No movies between {}m and {}m for channel {}",
                    min_duration.num_minutes(),
                    max_duration.num_minutes(),
                    channel.name
                )));
            }
            let idx = slot_index % fallback.len();
            return Ok(fallback[idx].clone());
        }

        // Rotate through candidates based on slot index
        let idx = slot_index % candidates.len();
        Ok(candidates[idx].clone())
    }
}

/// Normalize a show name or path component for slug comparison:
/// lowercase, non-alphanumeric runs collapsed to single hyphens, trimmed.
/// "Sailor Moon" and "sailor-moon" both normalize to "sailor-moon".
fn normalize_show_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut pending_hyphen = false;
    for c in name.chars() {
        if c.is_alphanumeric() {
            if pending_hyphen && !out.is_empty() {
                out.push('-');
            }
            pending_hyphen = false;
            out.extend(c.to_lowercase());
        } else {
            pending_hyphen = true;
        }
    }
    out
}

/// Rank a normalized component against a normalized slug.
/// 0 = exact, 1 = component starts with slug, 2 = contains. None = no match.
fn match_rank(component: &str, slug: &str) -> Option<usize> {
    if component == slug {
        Some(0)
    } else if component.starts_with(slug) {
        Some(1)
    } else if component.contains(slug) {
        Some(2)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::channel::{Channel, CommercialConfig, ScheduleTemplate};
    use crate::core::media::{MediaItem, MediaSource};
    use crate::core::time::TimingConfig;
    use crate::core::types::{MediaId, MediaType};
    use std::path::PathBuf;

    #[test]
    fn test_schedule_generator_creation() {
        let generator = ScheduleGenerator::new(Vec::new(), Vec::new());
        assert!(generator.channels.is_empty());
    }

    fn make_marathon_channel(block_duration: Option<Duration>) -> Channel {
        Channel {
            id: ChannelId::new("test-marathon"),
            name: "Test Marathon".to_string(),
            template: ScheduleTemplate::Marathon { block_duration },
            media_sources: vec![MediaSource {
                path: PathBuf::from("/test/media"),
                recursive: true,
                patterns: vec!["*.mkv".to_string()],
            }],
            commercial_config: CommercialConfig::default(),
            timing: TimingConfig::default(),
            audio_language: None,
            subtitle_language: None,
            transcode_resolution: None,
        }
    }

    fn make_episode(name: &str, duration_secs: i64) -> MediaItem {
        let mut item = MediaItem::new(
            MediaId::new(name),
            PathBuf::from(format!("/test/media/{}.mkv", name)),
            Duration::seconds(duration_secs),
            MediaType::Episode,
        );
        item.metadata.title = Some(name.to_string());
        item
    }

    #[test]
    fn test_auto_marathon_blocks_match_media_duration() {
        let channel = make_marathon_channel(None);
        let media = vec![
            make_episode("ep01", 1470), // 24m30s
            make_episode("ep02", 1440), // 24m
            make_episode("ep03", 1500), // 25m
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap();
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-marathon"), start)
            .unwrap();

        // Each block's duration should match its media's duration
        for block in &blocks {
            let block_dur = (block.end_time - block.start_time).num_seconds();
            let media_dur = block.primary_media.duration.num_seconds();
            assert_eq!(
                block_dur, media_dur,
                "Block duration {} != media duration {} for {}",
                block_dur,
                media_dur,
                block.primary_media.display_name()
            );
        }
    }

    #[test]
    fn test_auto_blocks_are_contiguous() {
        let channel = make_marathon_channel(None);
        let media = vec![
            make_episode("ep01", 1470),
            make_episode("ep02", 1440),
            make_episode("ep03", 1500),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap();
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-marathon"), start)
            .unwrap();

        // Blocks must be contiguous: block N end_time == block N+1 start_time
        for pair in blocks.windows(2) {
            assert_eq!(
                pair[0].end_time, pair[1].start_time,
                "Gap between blocks: {} -> {}",
                pair[0].end_time, pair[1].start_time
            );
        }

        // First block starts at the requested start time
        assert_eq!(blocks[0].start_time, start);
    }

    #[test]
    fn test_auto_minimum_block_duration() {
        // Media with very short duration should be clamped to 30s minimum
        let channel = make_marathon_channel(None);
        let media = vec![make_episode("tiny", 5)]; // 5 seconds
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap();
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-marathon"), start)
            .unwrap();

        for block in &blocks {
            let block_dur = (block.end_time - block.start_time).num_seconds();
            assert!(
                block_dur >= 30,
                "Block duration {}s is below 30s minimum",
                block_dur
            );
        }
    }

    #[test]
    fn test_normalize_show_name() {
        assert_eq!(normalize_show_name("Sailor Moon"), "sailor-moon");
        assert_eq!(normalize_show_name("sailor-moon"), "sailor-moon");
        assert_eq!(normalize_show_name("Lupin III (2)"), "lupin-iii-2");
        assert_eq!(normalize_show_name("Miss Kobayashi's Dragon Maid"), "miss-kobayashi-s-dragon-maid");
        assert_eq!(normalize_show_name("  __  "), "");
    }

    fn make_serialized_channel(schedule: Vec<(Weekday, Vec<&str>)>) -> Channel {
        Channel {
            id: ChannelId::new("test-serialized"),
            name: "Test Serialized".to_string(),
            template: ScheduleTemplate::Serialized {
                block_duration: Some(Duration::minutes(30)),
                schedule: schedule
                    .into_iter()
                    .map(|(d, s)| (d, s.into_iter().map(String::from).collect()))
                    .collect(),
            },
            media_sources: vec![MediaSource {
                path: PathBuf::from("/test/media"),
                recursive: true,
                patterns: vec!["*.mkv".to_string()],
            }],
            commercial_config: CommercialConfig::default(),
            timing: TimingConfig::default(),
            audio_language: None,
            subtitle_language: None,
            transcode_resolution: None,
        }
    }

    fn make_episode_at(path: &str, duration_secs: i64) -> MediaItem {
        MediaItem::new(
            MediaId::new(path),
            PathBuf::from(path),
            Duration::seconds(duration_secs),
            MediaType::Episode,
        )
    }

    #[test]
    fn test_slug_matches_spaced_directory_name() {
        // "sailor-moon" slug must match ".../Sailor Moon/..." on disk
        let channel = make_serialized_channel(vec![(Weekday::Sunday, vec!["sailor-moon"])]);
        let media = vec![
            make_episode_at("/test/media/Sailor Moon/Sailor Moon - 01.mkv", 1400),
            make_episode_at("/test/media/Dragon Ball/Dragon Ball - 01.mkv", 1400),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // a Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        assert!(blocks
            .iter()
            .all(|b| b.primary_media.path.to_string_lossy().contains("Sailor Moon")));
    }

    #[test]
    fn test_slug_prefers_exact_directory_over_superstring() {
        // "gundam" must select the "Gundam" show, not "Gundam Wing"
        let channel = make_serialized_channel(vec![(Weekday::Sunday, vec!["gundam"])]);
        let media = vec![
            make_episode_at("/test/media/Gundam Wing/Gundam Wing - 01.mkv", 1400),
            make_episode_at("/test/media/Gundam/Gundam - 01.mkv", 1400),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap();
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        assert!(blocks
            .iter()
            .all(|b| b.primary_media.path.to_string_lossy().contains("/Gundam/")));
    }

    #[test]
    fn test_fixed_duration_unchanged() {
        // Verify fixed-duration behavior is preserved
        let channel = make_marathon_channel(Some(Duration::minutes(30)));
        let media = vec![
            make_episode("ep01", 1470), // 24m30s — shorter than 30m block
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap();
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-marathon"), start)
            .unwrap();

        // All blocks should be exactly 30 minutes (media is shorter than block)
        for block in &blocks {
            let block_dur = (block.end_time - block.start_time).num_seconds();
            assert_eq!(block_dur, 1800, "Fixed block should be 30m (1800s), got {}s", block_dur);
        }
    }
}
