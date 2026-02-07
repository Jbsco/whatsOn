/*******************************************************************************
 *  Schedule Generator - Generate schedule blocks from templates
 ******************************************************************************/

use crate::core::{
    channel::{Channel, ScheduleTemplate},
    media::MediaItem,
    types::{BlockId, ChannelId, Weekday},
};
use chrono::{DateTime, Datelike, Duration, NaiveTime, TimeZone, Utc};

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

        while current_time < end_time {
            let block = self.generate_block(channel, current_time)?;
            current_time = block.end_time;
            blocks.push(block);
        }

        Ok(blocks)
    }

    /// Generate a single schedule block
    fn generate_block(
        &self,
        channel: &Channel,
        start_time: DateTime<Utc>,
    ) -> crate::Result<ScheduleBlock> {
        let block_duration = channel.block_duration();
        let end_time = start_time + block_duration;

        // Get primary media for this slot based on schedule template
        let primary_media = self.select_primary_media(channel, start_time)?;

        // Calculate gap for fillers
        let gap = if primary_media.duration < block_duration {
            block_duration - primary_media.duration
        } else {
            Duration::zero()
        };

        // Select fill media (commercials/interstitials)
        let fill_media = if gap > Duration::seconds(10) {
            // TODO: Integrate with GapFiller
            Vec::new()
        } else {
            Vec::new()
        };

        // Adjust end_time if media extends beyond block
        let actual_end = if primary_media.duration > block_duration {
            start_time + primary_media.duration
        } else {
            end_time
        };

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
    ) -> crate::Result<MediaItem> {
        match &channel.template {
            ScheduleTemplate::Serialized { schedule, .. } => {
                let weekday = Weekday::from_chrono(time.weekday());
                let day_schedule = schedule.get(&weekday).ok_or_else(|| {
                    crate::WhatsOnError::Scheduling(format!("No schedule for {:?}", weekday))
                })?;

                // Select show based on time slot
                let slot_index = self.calculate_slot_index(channel, time);
                let show_name = day_schedule
                    .get(slot_index % day_schedule.len())
                    .ok_or_else(|| crate::WhatsOnError::Scheduling("Empty schedule".into()))?;

                // Find media for this show
                self.find_media_by_show(channel, show_name)
            }
            ScheduleTemplate::Marathon { .. } => {
                // Sequential episodes of same show
                self.find_next_episode(channel)
            }
            ScheduleTemplate::Movies {
                min_duration,
                max_duration,
            } => {
                // Find a movie that fits within constraints
                self.find_movie(channel, *min_duration, *max_duration)
            }
        }
    }

    /// Calculate which time slot we're in
    fn calculate_slot_index(&self, channel: &Channel, time: DateTime<Utc>) -> usize {
        let day_start = time.date_naive().and_hms_opt(0, 0, 0).unwrap();
        let seconds_since_midnight = time
            .signed_duration_since(Utc.from_local_datetime(&day_start).unwrap())
            .num_seconds();

        let block_secs = channel.block_duration().num_seconds();
        (seconds_since_midnight / block_secs) as usize
    }

    /// Find media for a specific show
    fn find_media_by_show(&self, channel: &Channel, show_name: &str) -> crate::Result<MediaItem> {
        // Search media library for episodes of this show
        let episodes: Vec<_> = self
            .media_library
            .iter()
            .filter(|m| {
                m.path
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&show_name.to_lowercase())
                    || m.metadata
                        .title
                        .as_ref()
                        .map(|t| t.to_lowercase().contains(&show_name.to_lowercase()))
                        .unwrap_or(false)
            })
            .collect();

        if episodes.is_empty() {
            return Err(crate::WhatsOnError::MediaNotFound(show_name.into()));
        }

        // TODO: Implement episode tracking (not just first episode)
        Ok(episodes[0].clone())
    }

    /// Find next episode for marathon mode
    fn find_next_episode(&self, channel: &Channel) -> crate::Result<MediaItem> {
        // TODO: Implement episode progression tracking
        self.media_library
            .first()
            .cloned()
            .ok_or_else(|| crate::WhatsOnError::MediaNotFound("No media available".into()))
    }

    /// Find a movie within duration constraints
    fn find_movie(
        &self,
        channel: &Channel,
        min_duration: Duration,
        max_duration: Duration,
    ) -> crate::Result<MediaItem> {
        let candidates: Vec<_> = self
            .media_library
            .iter()
            .filter(|m| m.duration >= min_duration && m.duration <= max_duration)
            .collect();

        if candidates.is_empty() {
            return Err(crate::WhatsOnError::MediaNotFound(format!(
                "No movies between {}s and {}s",
                min_duration.num_seconds(),
                max_duration.num_seconds()
            )));
        }

        // TODO: Implement selection strategy (not just first)
        Ok(candidates[0].clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_schedule_generator_creation() {
        let generator = ScheduleGenerator::new(Vec::new(), Vec::new());
        assert!(generator.channels.is_empty());
    }
}
