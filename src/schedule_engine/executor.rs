/*******************************************************************************
 *  Schedule Executor - Runs schedules in real time, advancing blocks as needed
 ******************************************************************************/

use crate::schedule_engine::generator::{ScheduleBlock, ScheduleGenerator};
use crate::shared_state::{ChannelPlaybackState, SharedAppState, StateUpdate};
use chrono::{DateTime, Duration, TimeZone, Utc};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

/// The schedule executor drives playback state by tracking which schedule block
/// is current for each channel and advancing when blocks end. Generated
/// schedules live in `SharedAppState.schedule_cache` so API handlers (guide)
/// can serve them without regenerating.
pub struct ScheduleExecutor {
    state: SharedAppState,
}

impl ScheduleExecutor {
    pub fn new(state: SharedAppState) -> Self {
        Self { state }
    }

    /// Find the current block in a schedule for the given time.
    /// Returns (block_index, offset_into_block) or None if no block covers `now`.
    pub fn find_current_block(
        schedule: &[ScheduleBlock],
        now: DateTime<Utc>,
    ) -> Option<(usize, Duration)> {
        for (i, block) in schedule.iter().enumerate() {
            if block.start_time <= now && now < block.end_time {
                let offset = now.signed_duration_since(block.start_time);
                return Some((i, offset));
            }
        }
        None
    }

    /// Generate or retrieve cached schedule for a channel at the given time.
    /// Returns the schedule blocks (cloned from cache or freshly generated).
    ///
    /// See [`generate_schedule_window`] for the generation itself — shared
    /// with the API's cold-start fallback so both produce identical entries.
    async fn generate_or_cache(
        &mut self,
        channel_id: &str,
        now: DateTime<Utc>,
    ) -> crate::Result<Vec<ScheduleBlock>> {
        let date_key = now.format("%Y-%m-%d").to_string();

        let needs_generate = match self.state.schedule_cache.read().await.get(channel_id) {
            Some((cached_date, _)) => cached_date != &date_key,
            None => true,
        };

        if needs_generate {
            // #82: serialize generation (lock shared with the API fallback)
            // and run it OFF the async workers — it is pure CPU for seconds
            // to tens of seconds on a large library, and running it inline
            // blocked every worker after a cold start (even /health).
            let _g = self.state.generate_lock.lock().await;
            let still_needed = match self.state.schedule_cache.read().await.get(channel_id) {
                Some((cached_date, _)) => cached_date != &date_key,
                None => true,
            };
            if !still_needed {
                return Ok(self
                    .state
                    .schedule_cache
                    .read()
                    .await
                    .get(channel_id)
                    .map(|(_, b)| b.clone())
                    .unwrap_or_default());
            }
            let media = self.state.media().await?;
            let channels = self.state.config.channels.clone();
            let cid = channel_id.to_string();
            let (key, blocks) = tokio::task::spawn_blocking(move || {
                generate_schedule_window(&channels, (*media).clone(), &cid, now)
            })
            .await
            .map_err(|e| {
                crate::WhatsOnError::Scheduling(format!("generation task failed: {e}"))
            })??;

            info!(
                "Generated {} schedule blocks for channel '{}' on {}",
                blocks.len(),
                channel_id,
                key
            );

            self.state
                .schedule_cache
                .write()
                .await
                .insert(channel_id.to_string(), (key, blocks));
            // #100: warm restarts — persist after every generation
            self.state.persist_schedule_cache().await;
        }

        Ok(self
            .state
            .schedule_cache
            .read()
            .await
            .get(channel_id)
            .map(|(_, b)| b.clone())
            .unwrap_or_default())
    }

    /// Initialize: for all channels, generate schedule, find current block,
    /// populate ChannelPlaybackState, broadcast PlaybackStarted.
    pub async fn initialize(&mut self) {
        let now = Utc::now();
        let channel_ids: Vec<String> = self
            .state
            .config
            .channels
            .iter()
            .map(|c| c.id.0.clone())
            .collect();

        for channel_id in &channel_ids {
            match self.generate_or_cache(channel_id, now).await {
                Ok(schedule) => {
                    if let Some((idx, offset)) = Self::find_current_block(&schedule, now) {
                        let block = &schedule[idx];
                        info!(
                            "Channel '{}': now playing '{}' ({}m into {}m block)",
                            channel_id,
                            block.primary_media.display_name(),
                            offset.num_minutes(),
                            (block.end_time - block.start_time).num_minutes()
                        );

                        let playback_state = ChannelPlaybackState {
                            channel_id: channel_id.clone(),
                            current_block: Some(block.clone()),
                            playback_position: offset,
                            is_playing: true,
                            last_updated: now,
                        };

                        self.state.update_playback_state(playback_state).await;
                        self.state.broadcast(StateUpdate::PlaybackStarted {
                            channel_id: channel_id.clone(),
                            block: Box::new(block.clone()),
                        });
                    } else {
                        warn!(
                            "Channel '{}': no current block found at {}",
                            channel_id, now
                        );
                    }
                }
                Err(e) => {
                    warn!(
                        "Channel '{}': failed to generate schedule: {}",
                        channel_id, e
                    );
                }
            }
        }
    }

    /// Main executor loop: sleep until the earliest block end_time, then
    /// advance channels that transitioned. Exits when `cancel` is triggered.
    pub async fn run(mut self, cancel: CancellationToken) {
        info!("Schedule executor running");

        loop {
            // Find earliest block end across all channels
            let mut earliest_end: Option<DateTime<Utc>> = None;

            let states = self.state.get_all_states().await;
            for ps in states.values() {
                if let Some(ref block) = ps.current_block {
                    match earliest_end {
                        None => earliest_end = Some(block.end_time),
                        Some(e) if block.end_time < e => {
                            earliest_end = Some(block.end_time);
                        }
                        _ => {}
                    }
                }
            }

            let sleep_duration = match earliest_end {
                Some(end) => {
                    let wait = end.signed_duration_since(Utc::now());
                    if wait > Duration::zero() {
                        let wait_ms = wait.num_milliseconds().max(0) as u64;
                        debug!("Sleeping {}s until next block transition", wait_ms / 1000);
                        tokio::time::Duration::from_millis(wait_ms)
                    } else {
                        tokio::time::Duration::ZERO
                    }
                }
                None => {
                    debug!("No active blocks, sleeping 30s");
                    tokio::time::Duration::from_secs(30)
                }
            };

            // Sleep until the next transition, a refresh request (e.g. a
            // re-index finished), or cancellation.
            let refresh_notify = self.state.schedule_refresh.clone();
            let refreshed = tokio::select! {
                _ = cancel.cancelled() => {
                    info!("Schedule executor shutting down");
                    return;
                }
                _ = tokio::time::sleep(sleep_duration) => false,
                _ = refresh_notify.notified() => {
                    info!("Schedule refresh requested — regenerating from the database");
                    self.state.schedule_cache.write().await.clear();
                    true
                }
            };

            // Advance channels whose blocks have ended
            let now = Utc::now();
            let channel_ids: Vec<String> = self
                .state
                .config
                .channels
                .iter()
                .map(|c| c.id.0.clone())
                .collect();

            for channel_id in &channel_ids {
                let needs_advance = refreshed || {
                    let ps = self.state.get_playback_state(channel_id).await;
                    match ps {
                        Some(ref s) => match s.current_block {
                            Some(ref block) => now >= block.end_time,
                            None => true,
                        },
                        None => true,
                    }
                };

                if needs_advance {
                    match self.generate_or_cache(channel_id, now).await {
                        Ok(schedule) => {
                            if let Some((idx, offset)) = Self::find_current_block(&schedule, now) {
                                let block = &schedule[idx];
                                info!(
                                    "Channel '{}': advancing to '{}'",
                                    channel_id,
                                    block.primary_media.display_name()
                                );

                                let playback_state = ChannelPlaybackState {
                                    channel_id: channel_id.clone(),
                                    current_block: Some(block.clone()),
                                    playback_position: offset,
                                    is_playing: true,
                                    last_updated: now,
                                };

                                self.state.update_playback_state(playback_state).await;
                                self.state.broadcast(StateUpdate::PlaybackStarted {
                                    channel_id: channel_id.clone(),
                                    block: Box::new(block.clone()),
                                });
                            } else {
                                warn!("Channel '{}': no block found after advance", channel_id);
                            }
                        }
                        Err(e) => {
                            warn!(
                                "Channel '{}': schedule generation failed: {}",
                                channel_id, e
                            );
                        }
                    }
                }
            }
        }
    }
}

/// #82: one channel's full cached-window generation — (date_key, blocks
/// covering [maybe yesterday +] today + tomorrow) — shared by the executor
/// and `get_schedule`'s cold-start fallback so both produce IDENTICAL cache
/// entries. Broadcast-day-anchored channels need yesterday's chain for the
/// hours before today's anchor; a fallback writing a today-only entry would
/// starve their early hours for the rest of the day.
pub(crate) fn generate_schedule_window(
    channels: &[crate::core::channel::Channel],
    media: Vec<crate::core::media::MediaItem>,
    channel_id: &str,
    now: DateTime<Utc>,
) -> crate::Result<(String, Vec<ScheduleBlock>)> {
    // #231: with nothing indexed yet (a first start), every schedule entry
    // of every channel would fail and warn one by one. Say it once; the
    // startup index requests a fresh generation when it has stored media.
    if media.is_empty() {
        return Err(crate::WhatsOnError::Scheduling(
            "library is empty: schedules wait for the first index".to_string(),
        ));
    }
    let date_key = now.format("%Y-%m-%d").to_string();
    let generator = ScheduleGenerator::new(channels.to_vec(), media);

    let day_start = now.date_naive().and_hms_opt(0, 0, 0).unwrap();
    let start = Utc.from_local_datetime(&day_start).unwrap();
    let ch_id = crate::core::types::ChannelId::new(channel_id);
    let tomorrow_start = start + Duration::hours(24);

    // Broadcast-day-anchored auto channels generate [anchor, +24h) windows,
    // so wall-clock hours BEFORE today's anchor belong to yesterday's
    // chain — generate it too.
    let is_broadcast_day = channels
        .iter()
        .find(|c| c.id.0 == channel_id)
        .is_some_and(|c| c.is_broadcast_day_auto());
    let mut days = Vec::new();
    if is_broadcast_day {
        days.push(("previous broadcast day", start - Duration::hours(24)));
    }
    days.push(("today", start));
    days.push(("tomorrow", tomorrow_start));

    // A day in which no slot resolves is left out, so the other days stay
    // on air. The window fails only when no day produced a block.
    let mut blocks = Vec::new();
    let mut last_error = None;
    for (label, day_start) in days {
        match generator.generate_day_schedule(&ch_id, day_start) {
            Ok(day) => blocks.extend(day),
            Err(e) => {
                warn!("Channel '{}': {} failed: {}", channel_id, label, e);
                last_error = Some(e);
            }
        }
    }
    match last_error {
        Some(e) if blocks.is_empty() => Err(e),
        _ => Ok((date_key, blocks)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::media::MediaItem;
    use crate::core::types::{BlockId, ChannelId, MediaId, MediaType, Weekday};
    use std::path::PathBuf;

    fn make_block(channel: &str, start: DateTime<Utc>, minutes: i64, title: &str) -> ScheduleBlock {
        let mut media = MediaItem::new(
            MediaId::new(title),
            PathBuf::from(format!("/test/{}.mkv", title)),
            Duration::minutes(minutes),
            MediaType::Episode,
        );
        media.metadata.title = Some(title.to_string());
        ScheduleBlock {
            id: BlockId::generate(),
            channel_id: ChannelId::new(channel),
            start_time: start,
            end_time: start + Duration::minutes(minutes),
            primary_media: media,
            fill_media: vec![],
        }
    }

    #[test]
    fn test_empty_library_is_one_error_not_a_warning_per_entry() {
        // #231: generation stops before the generator walks any entry.
        let channel = crate::core::channel::Channel::new(
            ChannelId::new("some-channel"),
            "Some Channel".to_string(),
            crate::core::channel::ScheduleTemplate::Marathon {
                block_duration: None,
                order: crate::core::channel::MarathonOrder::Listed,
            },
        );
        let err = generate_schedule_window(&[channel], Vec::new(), "some-channel", Utc::now())
            .unwrap_err()
            .to_string();
        assert!(err.contains("library is empty"), "{err}");
    }

    /// A fixed-grid serialized channel with one show slug per listed weekday.
    fn serialized_channel(schedule: Vec<(Weekday, &str)>) -> crate::core::channel::Channel {
        let mut channel = crate::core::channel::Channel::new(
            ChannelId::new("serial"),
            "Serial".to_string(),
            crate::core::channel::ScheduleTemplate::Serialized {
                block_duration: Some(Duration::minutes(30)),
                schedule_start: None,
                schedule: schedule
                    .into_iter()
                    .map(|(day, show)| (day, vec![show.to_string()]))
                    .collect(),
            },
        );
        channel.media_sources = vec![crate::core::media::MediaSource {
            path: PathBuf::from("/test/media"),
            recursive: true,
            patterns: vec!["*.mkv".to_string()],
            exclude: Vec::new(),
        }];
        channel
    }

    fn show_four() -> Vec<MediaItem> {
        let path = "/test/media/Show Four/Show Four - 01.mkv";
        vec![MediaItem::new(
            MediaId::new(path),
            PathBuf::from(path),
            Duration::seconds(1400),
            MediaType::Episode,
        )]
    }

    /// Noon on 2026-02-08, a Sunday.
    fn sunday_noon() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 2, 8, 12, 0, 0).unwrap()
    }

    #[test]
    fn test_window_keeps_today_when_tomorrow_has_no_media() {
        let channel = serialized_channel(vec![
            (Weekday::Sunday, "show-four"),
            (Weekday::Monday, "no-such-show"),
        ]);
        let now = sunday_noon();
        let (_, blocks) = generate_schedule_window(&[channel], show_four(), "serial", now).unwrap();
        assert!(
            ScheduleExecutor::find_current_block(&blocks, now).is_some(),
            "today's program is on air"
        );
    }

    #[test]
    fn test_window_keeps_tomorrow_when_today_has_no_media() {
        let channel = serialized_channel(vec![
            (Weekday::Sunday, "no-such-show"),
            (Weekday::Monday, "show-four"),
        ]);
        let now = sunday_noon();
        let (_, blocks) = generate_schedule_window(&[channel], show_four(), "serial", now).unwrap();
        let monday = Utc.with_ymd_and_hms(2026, 2, 9, 0, 0, 0).unwrap();
        assert!(!blocks.is_empty());
        assert!(blocks.iter().all(|b| b.start_time >= monday));
    }

    #[test]
    fn test_window_errors_when_no_day_has_media() {
        let channel = serialized_channel(vec![
            (Weekday::Sunday, "no-such-show"),
            (Weekday::Monday, "no-such-show"),
        ]);
        let err = generate_schedule_window(&[channel], show_four(), "serial", sunday_noon())
            .unwrap_err()
            .to_string();
        assert!(err.contains("No schedulable media"), "{err}");
    }

    #[test]
    fn test_find_current_block_basic() {
        let now = Utc::now();
        let blocks = vec![
            make_block("ch1", now - Duration::minutes(30), 30, "show-a"),
            make_block("ch1", now, 30, "show-b"),
            make_block("ch1", now + Duration::minutes(30), 30, "show-c"),
        ];

        let result = ScheduleExecutor::find_current_block(&blocks, now);
        assert!(result.is_some());
        let (idx, offset) = result.unwrap();
        assert_eq!(idx, 1);
        assert_eq!(blocks[idx].primary_media.id, MediaId::new("show-b"));
        assert!(offset.num_seconds() < 2);
    }

    #[test]
    fn test_find_current_block_offset() {
        let now = Utc::now();
        let block_start = now - Duration::minutes(10);
        let blocks = vec![make_block("ch1", block_start, 30, "show-a")];

        let result = ScheduleExecutor::find_current_block(&blocks, now);
        assert!(result.is_some());
        let (_, offset) = result.unwrap();
        assert!((offset.num_minutes() - 10).abs() < 1);
    }

    #[test]
    fn test_find_current_block_none() {
        let now = Utc::now();
        let blocks = vec![make_block(
            "ch1",
            now + Duration::hours(1),
            30,
            "future-show",
        )];

        let result = ScheduleExecutor::find_current_block(&blocks, now);
        assert!(result.is_none());
    }

    #[test]
    fn test_find_current_block_at_boundary() {
        let now = Utc::now();
        let blocks = vec![make_block("ch1", now, 30, "show-a")];

        let result = ScheduleExecutor::find_current_block(&blocks, now);
        assert!(result.is_some());
        let (_, offset) = result.unwrap();
        assert_eq!(offset.num_seconds(), 0);
    }

    #[test]
    fn test_schedule_determinism() {
        // Same input produces same block ordering
        let now = Utc::now();
        let blocks1 = vec![
            make_block("ch1", now, 30, "show-a"),
            make_block("ch1", now + Duration::minutes(30), 30, "show-b"),
        ];
        let blocks2 = vec![
            make_block("ch1", now, 30, "show-a"),
            make_block("ch1", now + Duration::minutes(30), 30, "show-b"),
        ];

        let r1 = ScheduleExecutor::find_current_block(&blocks1, now);
        let r2 = ScheduleExecutor::find_current_block(&blocks2, now);

        assert_eq!(r1.unwrap().0, r2.unwrap().0);
    }
}
