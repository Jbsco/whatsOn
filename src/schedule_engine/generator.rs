/*******************************************************************************
 *  Schedule Generator - Generate schedule blocks from templates
 ******************************************************************************/

use crate::core::{
    channel::{Channel, ScheduleTemplate},
    media::MediaItem,
    types::{BlockId, ChannelId, Weekday},
};
use chrono::{DateTime, Datelike, Duration, TimeZone, Utc};
use tracing::warn;

/// A schedule block representing a time slot
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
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
    /// Normalized path components (+ title) per media item, precomputed once —
    /// slug matching over a 25k-file library re-normalized ~100k strings PER
    /// BLOCK before this cache (~18 s per channel-day at startup).
    norm_components: Vec<Vec<String>>,
    /// Playlist-source entry basenames (parsed once per generator)
    playlist_sets: std::collections::HashMap<std::path::PathBuf, std::collections::HashSet<String>>,
    /// The same entries in PLAYLIST ORDER (pseudo-show episode order, #69)
    playlist_orders: std::collections::HashMap<std::path::PathBuf, Vec<String>>,
    /// #100: lowercased file basename → library indices (library order).
    /// Playlist entry resolution was a full library scan PER ENTRY
    /// (O(entries × library) — a 347 s generation on a 33k library);
    /// this map makes it O(entries + library).
    basename_index: std::collections::HashMap<String, Vec<usize>>,
    /// Bump-affinity classification per channel id (the pool classification
    /// runs against the whole show corpus — cache it per generator instead of
    /// re-running for every generated day).
    bump_affinity: std::cell::RefCell<
        std::collections::HashMap<String, std::sync::Arc<Vec<std::collections::HashSet<String>>>>,
    >,
    /// Mean episode seconds per (channel id, show slug) — feeds the auto-chain
    /// wrap estimate, which would otherwise rescan the library per lineup
    /// entry per block (O(blocks × entries × library)).
    show_mean_secs: std::cell::RefCell<std::collections::HashMap<(String, String), i64>>,
}

impl ScheduleGenerator {
    pub fn new(channels: Vec<Channel>, media_library: Vec<MediaItem>) -> Self {
        let norm_components = media_library
            .iter()
            .map(|item| {
                item.path
                    .components()
                    .filter_map(|c| c.as_os_str().to_str())
                    .map(normalize_show_name)
                    .chain(item.metadata.title.iter().map(|t| normalize_show_name(t)))
                    .collect::<Vec<_>>()
            })
            .collect();
        // Entry basenames for playlist sources (.mpcpl/.m3u), parsed once —
        // membership checks replace path-prefix checks for these sources.
        let mut playlist_sets: std::collections::HashMap<
            std::path::PathBuf,
            std::collections::HashSet<String>,
        > = std::collections::HashMap::new();
        let mut playlist_orders: std::collections::HashMap<std::path::PathBuf, Vec<String>> =
            std::collections::HashMap::new();
        for ch in &channels {
            for src in &ch.media_sources {
                if src.is_playlist() && !playlist_sets.contains_key(&src.path) {
                    let ordered = src.playlist_entries_ordered();
                    playlist_sets.insert(src.path.clone(), ordered.iter().cloned().collect());
                    playlist_orders.insert(src.path.clone(), ordered);
                }
            }
        }
        // #100: one pass builds the basename index every playlist lookup
        // uses (construction warning below + per-slot resolution later).
        let mut basename_index: std::collections::HashMap<String, Vec<usize>> =
            std::collections::HashMap::new();
        for (i, m) in media_library.iter().enumerate() {
            if let Some(f) = m.path.file_name() {
                basename_index
                    .entry(f.to_string_lossy().to_lowercase())
                    .or_default()
                    .push(i);
            }
        }

        // Visibility for #69's "a few files play then repeat": entries a
        // playlist names but the index cannot resolve silently shrink the
        // candidate pool. Say so, once, at construction.
        for (path, order) in &playlist_orders {
            let root = path.parent();
            let resolved = order
                .iter()
                .filter(|base| {
                    basename_index.get(*base).is_some_and(|idxs| {
                        idxs.iter().any(|&i| {
                            root.map(|r| media_library[i].path.starts_with(r))
                                .unwrap_or(false)
                        })
                    })
                })
                .count();
            if resolved < order.len() {
                tracing::warn!(
                    "playlist {:?}: only {}/{} entries resolve to indexed media — unresolved entries are skipped",
                    path.file_name().unwrap_or_default(),
                    resolved,
                    order.len()
                );
            }
        }
        // #69 field finding: a playlist named one thing while the schedule
        // references another silently falls back to directory matching. Surface the missed wiring with the exact slug
        // to schedule (or rename the playlist to a scheduled slug).
        for ch in &channels {
            for (file, slug) in Self::unreferenced_playlists(ch) {
                tracing::warn!(
                    "channel {}: playlist {:?} (slug \"{}\") is not referenced by any scheduled program — schedule \"{}\" (or rename the playlist to match a scheduled slug) to air its entries in playlist order",
                    ch.id.0,
                    file,
                    slug,
                    slug
                );
            }
        }
        Self {
            channels,
            media_library,
            norm_components,
            playlist_sets,
            playlist_orders,
            basename_index,
            bump_affinity: std::cell::RefCell::new(std::collections::HashMap::new()),
            show_mean_secs: std::cell::RefCell::new(std::collections::HashMap::new()),
        }
    }

    /// Does `item` belong to this source's view? Directory sources use path
    /// prefixes; playlist sources use basename membership within the
    /// playlist's directory tree. Excludes apply to both.
    fn in_source(&self, src: &crate::core::media::MediaSource, item: &MediaItem) -> bool {
        if let Some(names) = self.playlist_sets.get(&src.path) {
            let under = src
                .path
                .parent()
                .map(|p| item.path.starts_with(p))
                .unwrap_or(false);
            let named = item
                .path
                .file_name()
                .map(|f| names.contains(&f.to_string_lossy().to_lowercase()))
                .unwrap_or(false);
            under && named && !src.is_excluded(&item.path)
        } else {
            item.path.starts_with(&src.path) && !src.is_excluded(&item.path)
        }
    }

    /// Generate 24-hour schedule for a channel starting from given time.
    ///
    /// Fixed block_duration channels fill a wall-clock grid. Auto channels
    /// chain blocks sized to their media (no dead air), inserting one bump
    /// between programs when the channel has commercial pools. Auto channels
    /// with a schedule_start anchor generate the BROADCAST day: the window
    /// for date D is [D@anchor local, D+1@anchor local).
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

        let is_auto = channel.block_duration().is_none();

        let (gen_start, gen_end) = match &channel.template {
            ScheduleTemplate::Serialized {
                schedule_start: Some(anchor),
                block_duration: None,
                ..
            } => {
                // Broadcast-day chain: block 0 airs at the local anchor time.
                let local_date = start.with_timezone(&chrono::Local).date_naive();
                let anchor_utc = chrono::Local
                    .from_local_datetime(&local_date.and_time(*anchor))
                    .earliest()
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or(start);
                (anchor_utc, anchor_utc + Duration::hours(24))
            }
            _ => (start, start + Duration::hours(24)),
        };

        let blocks = if is_auto {
            self.generate_auto_chain(channel, gen_start, gen_end)
        } else {
            self.generate_fixed_grid(channel, gen_start, gen_end)
        };

        if blocks.is_empty() {
            return Err(crate::WhatsOnError::Scheduling(format!(
                "No schedulable media for channel '{}' — every slot failed",
                channel.name
            )));
        }

        Ok(blocks)
    }

    /// Fixed-duration grid: one block per wall-clock slot; an unresolvable
    /// slot leaves a gap (the grid must stay aligned).
    fn generate_fixed_grid(
        &self,
        channel: &Channel,
        start: DateTime<Utc>,
        end_time: DateTime<Utc>,
    ) -> Vec<ScheduleBlock> {
        let mut blocks = Vec::new();
        let mut current_time = start;
        let mut block_index = 0usize;

        while current_time < end_time {
            match self.generate_block(channel, current_time, block_index) {
                Ok(block) => {
                    current_time = block.end_time;
                    blocks.push(block);
                }
                Err(e) => {
                    // One unresolvable slot must not take down the channel's
                    // whole day: log it, skip past the slot, and keep going.
                    warn!(
                        "Channel '{}': skipping slot at {}: {}",
                        channel.name, current_time, e
                    );
                    current_time += channel
                        .block_duration()
                        .unwrap_or_else(|| Duration::minutes(30));
                }
            }
            block_index += 1;
        }

        blocks
    }

    /// Sequential chain: every block is sized to its media, back to back —
    /// dead air is structurally impossible. One bump plays between programs
    /// when the channel has commercial pools, chosen SHOW-AFFINE: the bump at
    /// the junction of show X → show Y prefers Y-affinity ("up next"), then
    /// X-affinity, then generic — and a bump referencing any other show is
    /// never eligible there. An unresolvable entry is skipped WITHOUT
    /// advancing time (the next entry starts immediately).
    fn generate_auto_chain(
        &self,
        channel: &Channel,
        start: DateTime<Utc>,
        end_time: DateTime<Utc>,
    ) -> Vec<ScheduleBlock> {
        use crate::schedule_engine::bumps;

        let bump_items = self.pool_media(channel);
        let source_roots: Vec<std::path::PathBuf> = channel
            .media_sources
            .iter()
            .map(|s| s.path.clone())
            .collect();
        // Classify the pool once per chain. The show corpus spans EVERY
        // channel's sources (global knowledge): a marathon scoped to one
        // show's subdir would otherwise know nothing of other shows, and
        // their bumps — classified "generic" — would air at its junctions
        // (one series' bump inside a different series' marathon).
        let affinities = if bump_items.is_empty() {
            std::sync::Arc::new(Vec::new())
        } else {
            let cached = self.bump_affinity.borrow().get(&channel.id.0).cloned();
            match cached {
                Some(a) => a,
                None => {
                    let corpus_roots: Vec<std::path::PathBuf> = {
                        let mut roots: Vec<std::path::PathBuf> = self
                            .channels
                            .iter()
                            .flat_map(|c| c.media_sources.iter().map(|s| s.path.clone()))
                            .collect();
                        roots.sort();
                        roots.dedup();
                        roots
                    };
                    let library: Vec<&MediaItem> = self.media_library.iter().collect();
                    let corpus = bumps::build_show_corpus(
                        &library,
                        &corpus_roots,
                        &channel.commercial_config.show_aliases,
                    );
                    let a = std::sync::Arc::new(
                        bumps::BumpClassifier::new(corpus).classify_all(&bump_items),
                    );
                    self.bump_affinity
                        .borrow_mut()
                        .insert(channel.id.0.clone(), a.clone());
                    a
                }
            }
        };

        let mut blocks = Vec::new();
        let mut current_time = start;
        let mut content_index = 0usize;
        let mut consecutive_failures = 0usize;
        // The last program block, held back until we know what FOLLOWS it —
        // the junction bump wants the next show's identity ("up next").
        let mut pending: Option<ScheduleBlock> = None;

        while current_time < end_time {
            match self.generate_block(channel, current_time, content_index) {
                Ok(next) => {
                    consecutive_failures = 0;
                    let next = if let Some(prev) = pending.take() {
                        let mut next_start = prev.end_time;
                        if !bump_items.is_empty() {
                            let prev_show = bumps::show_key_of(&prev.primary_media, &source_roots);
                            let next_show = bumps::show_key_of(&next.primary_media, &source_roots);
                            let seed = Self::bump_seed(&channel.id, prev.end_time);
                            if let Some(bi) = bumps::pick_affine_bump(
                                &affinities,
                                prev_show.as_deref(),
                                next_show.as_deref(),
                                seed,
                            ) {
                                let bump = bump_items[bi].clone();
                                let bump_end = next_start + bump.duration.max(Duration::seconds(1));
                                blocks.push(prev);
                                blocks.push(ScheduleBlock {
                                    id: BlockId::generate(),
                                    channel_id: channel.id.clone(),
                                    start_time: next_start,
                                    end_time: bump_end,
                                    primary_media: bump,
                                    fill_media: Vec::new(),
                                });
                                next_start = bump_end;
                            } else {
                                blocks.push(prev);
                            }
                        } else {
                            blocks.push(prev);
                        }
                        // Shift the lookahead block to its true start (after
                        // the junction bump). Media choice is index+date
                        // driven, so a sub-minute shift never changes it.
                        let dur = next.end_time - next.start_time;
                        ScheduleBlock {
                            start_time: next_start,
                            end_time: next_start + dur,
                            ..next
                        }
                    } else {
                        next
                    };
                    current_time = next.end_time;
                    pending = Some(next);
                }
                Err(e) => {
                    warn!(
                        "Channel '{}': skipping entry {}: {}",
                        channel.name, content_index, e
                    );
                    consecutive_failures += 1;
                    // A full cycle of failures means nothing resolves — stop.
                    if consecutive_failures > 500 {
                        break;
                    }
                }
            }
            content_index += 1;
        }
        if let Some(last) = pending {
            blocks.push(last);
        }

        blocks
    }

    /// Deterministic per-junction seed (stable across regenerations)
    fn bump_seed(channel_id: &ChannelId, at: DateTime<Utc>) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut h = DefaultHasher::new();
        channel_id.0.hash(&mut h);
        at.timestamp().hash(&mut h);
        h.finish()
    }

    /// Media items in the channel's commercial pools (path-ordered)
    fn pool_media(&self, channel: &Channel) -> Vec<&MediaItem> {
        let pools = &channel.commercial_config.pools;
        if pools.is_empty() {
            return Vec::new();
        }
        let mut items: Vec<&MediaItem> = self
            .media_library
            .iter()
            .filter(|m| pools.iter().any(|p| m.path.starts_with(&p.path)))
            .collect();
        items.sort_by(|a, b| a.path.cmp(&b.path));
        items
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
            ScheduleTemplate::Serialized {
                schedule,
                schedule_start,
                ..
            } => {
                // Anchored channels do slot math on the local wall clock with
                // slot 0 = schedule_start (the broadcast-day model: hours
                // before the anchor belong to the previous day's lineup).
                // Unanchored channels keep the original UTC-midnight slots.
                let (weekday, slot_index, airing_date) = match schedule_start {
                    Some(anchor) => {
                        let local = time.with_timezone(&chrono::Local).naive_local();
                        let block_secs = channel.block_duration().map(|d| d.num_seconds());
                        let (wd, slot, date) =
                            anchored_slot(local, *anchor, block_secs, block_index);
                        (wd, slot, date)
                    }
                    None => {
                        let slot = if is_auto {
                            block_index
                        } else {
                            self.calculate_slot_index(channel, time)
                        };
                        (
                            Weekday::from_chrono(time.weekday()),
                            slot,
                            time.date_naive(),
                        )
                    }
                };

                let day_schedule = schedule.get(&weekday).ok_or_else(|| {
                    crate::WhatsOnError::Scheduling(format!("No schedule for {:?}", weekday))
                })?;
                let entry_index = slot_index % day_schedule.len();
                let show_name = day_schedule
                    .get(entry_index)
                    .ok_or_else(|| crate::WhatsOnError::Scheduling("Empty schedule".into()))?;

                // Airing ordinal: every scheduled airing of this show advances
                // one episode, week over week, computed from config + date alone.
                // Fixed grids count configured entries only, so overnight wraps
                // of the lineup replay the same episodes (early-morning reruns).
                // Auto chains wrap the lineup all day; there each wrap is a new
                // airing, so the ordinal must count wraps too.
                let airing = if is_auto {
                    self.auto_airing_ordinal(channel, schedule, show_name, airing_date, slot_index)
                } else {
                    airing_ordinal(schedule, show_name, airing_date, entry_index)
                };
                self.find_media_by_show(channel, show_name, airing)
            }
            ScheduleTemplate::Marathon { .. } => {
                let slot_index = if is_auto {
                    block_index
                } else {
                    self.calculate_slot_index(channel, time)
                };
                self.find_next_episode(channel, slot_index, time.date_naive())
            }
            ScheduleTemplate::Movies {
                min_duration,
                max_duration,
            } => {
                let slot_index = self.calculate_slot_index(channel, time);
                self.find_movie(
                    channel,
                    *min_duration,
                    *max_duration,
                    slot_index,
                    time.date_naive(),
                )
            }
        }
    }

    /// Calculate which time slot we're in (only valid for fixed-duration blocks)
    fn calculate_slot_index(&self, channel: &Channel, time: DateTime<Utc>) -> usize {
        let day_start = time.date_naive().and_hms_opt(0, 0, 0).unwrap();
        let seconds_since_midnight = time
            .signed_duration_since(Utc.from_local_datetime(&day_start).unwrap())
            .num_seconds();

        let block_secs = channel
            .block_duration()
            .expect("calculate_slot_index called with auto block_duration")
            .num_seconds();
        (seconds_since_midnight / block_secs) as usize
    }

    /// Channel media in media_sources LIST ORDER (#60 `listed`): each
    /// source's items path-sorted, sources concatenated in configured order.
    /// An item matched by several sources counts once, at its first source.
    fn channel_media_listed(&self, channel: &Channel) -> Vec<&MediaItem> {
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<&MediaItem> = Vec::new();
        for src in &channel.media_sources {
            let batch: Vec<&MediaItem> = if src.is_playlist() {
                // Playlist entries keep PLAYLIST order — the ordering is the
                // playlist's entire point (#69).
                self.playlist_ordered_items(src)
                    .into_iter()
                    .filter(|m| seen.insert(&m.path))
                    .collect()
            } else {
                let mut b: Vec<&MediaItem> = self
                    .media_library
                    .iter()
                    .filter(|m| self.in_source(src, m) && seen.insert(&m.path))
                    .collect();
                b.sort_by(|a, b| a.path.cmp(&b.path));
                b
            };
            out.extend(batch);
        }
        out
    }

    /// #69 field finding: a playlist whose stem slug no scheduled program
    /// references never airs playlist-ordered — its entries reach the
    /// channel only through generic directory matching (path-sorted, the
    /// pre-#69 behavior). Returns (playlist file name, expected slug) pairs
    /// so construction can warn actionably.
    fn unreferenced_playlists(channel: &Channel) -> Vec<(String, String)> {
        let crate::core::channel::ScheduleTemplate::Serialized { schedule, .. } = &channel.template
        else {
            return Vec::new();
        };
        let slugs: std::collections::HashSet<String> = schedule
            .values()
            .flatten()
            .map(|s| normalize_show_name(s))
            .collect();
        channel
            .media_sources
            .iter()
            .filter(|s| s.is_playlist())
            .filter_map(|src| {
                let stem = src.path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let slug = normalize_show_name(stem);
                (!slug.is_empty() && !slugs.contains(&slug)).then(|| {
                    (
                        src.path
                            .file_name()
                            .map(|f| f.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        slug,
                    )
                })
            })
            .collect()
    }

    /// #69: resolve a schedule slug against the channel's playlist sources.
    /// Returns None when the slug names no playlist; Some(episodes) — the
    /// playlist's indexed entries in playlist order — when it does.
    fn playlist_show_episodes(
        &self,
        channel: &Channel,
        show_name: &str,
    ) -> Option<Vec<&MediaItem>> {
        let want = normalize_show_name(show_name);
        for src in channel.media_sources.iter().filter(|s| s.is_playlist()) {
            let stem = src.path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if normalize_show_name(stem) != want {
                continue;
            }
            return Some(self.playlist_ordered_items(src));
        }
        None
    }

    /// A playlist source's indexed items in PLAYLIST order (#69): entries
    /// resolve to media by basename under the playlist's tree; unresolved
    /// entries are skipped (a warning is logged at construction).
    fn playlist_ordered_items(&self, src: &crate::core::media::MediaSource) -> Vec<&MediaItem> {
        let Some(order) = self.playlist_orders.get(&src.path) else {
            return Vec::new();
        };
        let mut eps = Vec::new();
        for base in order {
            // #100: candidates by basename (map lookup), first one inside
            // this source wins — identical semantics to the old full scan
            // (library order preserved within candidates), O(1) per entry.
            if let Some(item) = self.basename_index.get(base).and_then(|idxs| {
                idxs.iter()
                    .map(|&i| &self.media_library[i])
                    .find(|m| self.in_source(src, m))
            }) {
                eps.push(item);
            }
        }
        eps
    }

    /// Filter media library to items whose path starts with one of the channel's media_sources paths
    fn channel_media(&self, channel: &Channel) -> Vec<&MediaItem> {
        self.media_library
            .iter()
            .filter(|m| {
                channel
                    .media_sources
                    .iter()
                    .any(|src| self.in_source(src, m))
            })
            .collect()
    }

    /// Find media for a specific show, filtered by channel source paths.
    /// `airing` selects the episode: episodes are path-ordered and advance
    /// one per airing, wrapping when the show runs out.
    fn find_media_by_show(
        &self,
        channel: &Channel,
        show_name: &str,
        airing: usize,
    ) -> crate::Result<MediaItem> {
        // #69: a playlist source doubles as a pseudo-show — schedule it by
        // its normalized file stem ("Roadtrip Mix.mpcpl" → roadtrip-mix)
        // alongside regular slugs. Episodes air in PLAYLIST order (no path
        // sort), advancing serially per airing exactly like show episodes.
        if let Some(eps) = self.playlist_show_episodes(channel, show_name) {
            if eps.is_empty() {
                return Err(crate::WhatsOnError::MediaNotFound(format!(
                    "playlist show {} has no indexed entries",
                    show_name
                )));
            }
            return Ok(eps[airing % eps.len()].clone());
        }

        let mut episodes = self.show_episodes(channel, show_name);

        if episodes.is_empty() {
            return Err(crate::WhatsOnError::MediaNotFound(show_name.into()));
        }

        episodes.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(episodes[airing % episodes.len()].clone())
    }

    /// Mean episode length for a show on this channel, in seconds. Feeds the
    /// wrap estimate below; playlist pseudo-shows measure their playlist
    /// entries. An unresolvable show falls back to 30 minutes so one bad slug
    /// cannot zero a lineup's wrap length. Memoized per (channel, show).
    fn mean_episode_secs(&self, channel: &Channel, show_name: &str) -> i64 {
        let key = (channel.id.0.clone(), show_name.to_string());
        if let Some(secs) = self.show_mean_secs.borrow().get(&key) {
            return *secs;
        }
        let eps = self
            .playlist_show_episodes(channel, show_name)
            .unwrap_or_else(|| self.show_episodes(channel, show_name));
        let secs = if eps.is_empty() {
            1800
        } else {
            let total: i64 = eps.iter().map(|m| m.duration.num_seconds()).sum();
            (total / eps.len() as i64).max(30)
        };
        self.show_mean_secs.borrow_mut().insert(key, secs);
        secs
    }

    /// Wrap-aware airing ordinal for AUTO serialized chains. The day's lineup
    /// wraps back to back all day, and every wrap is a fresh airing (unlike
    /// fixed grids, whose overnight wraps are reruns). Within the day the
    /// count is exact from slot_index; prior days are estimated from mean
    /// episode durations, the same way find_next_episode strides marathons:
    /// wraps per day = ceil(86400 / lineup seconds). The estimate makes day
    /// boundaries approximate (a boundary can skip or repeat about one
    /// episode as durations drift; bump time is not modeled) but keeps
    /// generation stateless: same config + date + library, same schedule.
    fn auto_airing_ordinal(
        &self,
        channel: &Channel,
        schedule: &std::collections::HashMap<Weekday, Vec<String>>,
        show_name: &str,
        date: chrono::NaiveDate,
        slot_index: usize,
    ) -> usize {
        use chrono::Datelike;

        // Estimated airings of this show on one weekday: wraps of that day's
        // lineup times its occurrences per wrap.
        let est_day = |wd: &Weekday| -> usize {
            let Some(day) = schedule.get(wd) else {
                return 0;
            };
            let occurrences = day.iter().filter(|s| s.as_str() == show_name).count();
            if occurrences == 0 {
                return 0;
            }
            let wrap_secs: i64 = day
                .iter()
                .map(|s| self.mean_episode_secs(channel, s))
                .sum::<i64>()
                .max(30);
            let wraps = ((86_400 + wrap_secs - 1) / wrap_secs).max(1) as usize;
            wraps * occurrences
        };

        let today_pos = date.weekday().num_days_from_monday() as usize;
        let day = match schedule.get(&WEEK[today_pos]) {
            Some(d) if !d.is_empty() => d,
            _ => return 0,
        };
        let entry_index = slot_index % day.len();
        let per_wrap = day.iter().filter(|s| s.as_str() == show_name).count();
        let today = (slot_index / day.len()) * per_wrap
            + day[..entry_index]
                .iter()
                .filter(|s| s.as_str() == show_name)
                .count();

        let weekly: usize = WEEK.iter().map(est_day).sum();
        let prior_days: usize = WEEK[..today_pos].iter().map(est_day).sum();

        // Monday-anchored week ordinal, matching airing_ordinal.
        let week_ordinal = (day_ordinal(date) - today_pos) / 7;
        week_ordinal * weekly + prior_days + today
    }

    /// Collect all episodes matching a show name, best match rank only.
    ///
    /// Schedule entries are slugs ("some-show"); on-disk names are free-form
    /// ("Some Show"). Both sides are normalized (lowercase, non-alphanumeric
    /// runs collapsed to hyphens) and compared per path component, so a slug
    /// matches its directory or file name regardless of separator style.
    ///
    /// Rank prefers exact component matches over prefixes over substrings, so
    /// "show" selects a "Show" directory over "Show Sequel" when both exist.
    fn show_episodes(&self, channel: &Channel, show_name: &str) -> Vec<&MediaItem> {
        let slug = normalize_show_name(show_name);
        if slug.is_empty() {
            return Vec::new();
        }

        let mut best_rank = usize::MAX;
        let mut matched: Vec<(usize, &MediaItem)> = Vec::new();

        for (i, item) in self.media_library.iter().enumerate() {
            let in_view = channel
                .media_sources
                .iter()
                .any(|src| self.in_source(src, item));
            if !in_view {
                continue;
            }
            let rank = self.norm_components[i]
                .iter()
                .filter_map(|n| match_rank(n, &slug))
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

    /// Find next episode for marathon mode, filtered by channel source paths.
    /// Rotation continues across days: each date offsets the sequence by the
    /// (estimated) number of blocks per day, so midnight doesn't reset to the
    /// same episodes.
    fn find_next_episode(
        &self,
        channel: &Channel,
        slot_index: usize,
        date: chrono::NaiveDate,
    ) -> crate::Result<MediaItem> {
        // #60: `listed` follows the media_sources list order; `rotate` is the
        // historical path-sorted pool. Both keep the daily stride below —
        // rotation only ever changed the day's starting offset, and the
        // stride is what stops midnight from resetting to the same episodes.
        // Playlist-bearing channels always assemble listed-style: a playlist
        // is an explicit ordering, and path-sorting its entries is what
        // produced the #69 gap-loop (subset resolving, out of order).
        // `rotate` still applies the daily starting offset below either way.
        let has_playlist = channel.media_sources.iter().any(|s| s.is_playlist());
        let listed = has_playlist
            || matches!(
                channel.template,
                crate::core::channel::ScheduleTemplate::Marathon {
                    order: crate::core::channel::MarathonOrder::Listed,
                    ..
                }
            );
        let mut candidates = if listed {
            self.channel_media_listed(channel)
        } else {
            self.channel_media(channel)
        };

        if candidates.is_empty() {
            return Err(crate::WhatsOnError::MediaNotFound(format!(
                "No media for channel {}",
                channel.name
            )));
        }

        if !listed {
            candidates.sort_by(|a, b| a.path.cmp(&b.path));
        }

        // Blocks per day: exact for fixed durations, estimated from the mean
        // episode length for auto. Only used as a deterministic daily stride.
        let blocks_per_day = match channel.block_duration() {
            Some(d) => (86_400 / d.num_seconds().max(30)) as usize,
            None => {
                let total: i64 = candidates.iter().map(|m| m.duration.num_seconds()).sum();
                let avg = (total / candidates.len() as i64).max(30);
                (86_400 / avg) as usize
            }
        };

        let idx = day_ordinal(date) * blocks_per_day.max(1) + slot_index;
        Ok(candidates[idx % candidates.len()].clone())
    }

    /// Find a movie within duration constraints, filtered by channel source paths.
    /// Rotation is offset per day so the lineup changes across days.
    fn find_movie(
        &self,
        channel: &Channel,
        min_duration: Duration,
        max_duration: Duration,
        slot_index: usize,
        date: chrono::NaiveDate,
    ) -> crate::Result<MediaItem> {
        let channel_items = self.channel_media(channel);

        let mut candidates: Vec<_> = channel_items
            .into_iter()
            .filter(|m| m.duration >= min_duration && m.duration <= max_duration)
            .collect();

        if candidates.is_empty() {
            // Fallback: if no items match duration constraints, use any channel media
            candidates = self.channel_media(channel);
            if candidates.is_empty() {
                return Err(crate::WhatsOnError::MediaNotFound(format!(
                    "No movies between {}m and {}m for channel {}",
                    min_duration.num_minutes(),
                    max_duration.num_minutes(),
                    channel.name
                )));
            }
        }

        candidates.sort_by(|a, b| a.path.cmp(&b.path));

        let slots_per_day = (86_400 / min_duration.num_seconds().max(60)) as usize;
        let idx = day_ordinal(date) * slots_per_day.max(1) + slot_index;
        Ok(candidates[idx % candidates.len()].clone())
    }
}

/// Monday-first week, the ordering airing math anchors to.
const WEEK: [Weekday; 7] = [
    Weekday::Monday,
    Weekday::Tuesday,
    Weekday::Wednesday,
    Weekday::Thursday,
    Weekday::Friday,
    Weekday::Saturday,
    Weekday::Sunday,
];

/// Days since the common era, as a rotation seed. Deterministic from the date.
fn day_ordinal(date: chrono::NaiveDate) -> usize {
    use chrono::Datelike;
    date.num_days_from_ce().max(0) as usize
}

/// Slot math for an anchored broadcast day: shift the wall clock back by the
/// anchor so slot 0 lands at `schedule_start`, then derive the weekday, slot
/// index (fixed durations only — auto uses `block_index`), and airing date
/// from the shifted time. Pure so it is testable without a timezone.
fn anchored_slot(
    local: chrono::NaiveDateTime,
    anchor: chrono::NaiveTime,
    block_secs: Option<i64>,
    block_index: usize,
) -> (Weekday, usize, chrono::NaiveDate) {
    use chrono::Timelike;

    let shifted = local - Duration::seconds(anchor.num_seconds_from_midnight() as i64);
    let weekday = Weekday::from_chrono(shifted.weekday());
    let slot = match block_secs {
        Some(secs) => (shifted.time().num_seconds_from_midnight() as i64 / secs.max(30)) as usize,
        None => block_index,
    };
    (weekday, slot, shifted.date())
}

/// Ordinal of this airing of `show_name`: total airings that occur before the
/// given weekday + entry position, plus all airings in prior weeks. Every
/// scheduled airing advances one episode, computed from config + date alone.
fn airing_ordinal(
    schedule: &std::collections::HashMap<Weekday, Vec<String>>,
    show_name: &str,
    date: chrono::NaiveDate,
    entry_index: usize,
) -> usize {
    use chrono::Datelike;

    let weekly: usize = WEEK
        .iter()
        .filter_map(|d| schedule.get(d))
        .flatten()
        .filter(|s| s.as_str() == show_name)
        .count();
    if weekly == 0 {
        return 0;
    }

    let today_pos = date.weekday().num_days_from_monday() as usize;
    let prior_days: usize = WEEK[..today_pos]
        .iter()
        .filter_map(|d| schedule.get(d))
        .flatten()
        .filter(|s| s.as_str() == show_name)
        .count();
    let prior_today = schedule
        .get(&WEEK[today_pos])
        .map(|day| {
            day[..entry_index.min(day.len())]
                .iter()
                .filter(|s| s.as_str() == show_name)
                .count()
        })
        .unwrap_or(0);

    // Monday-anchored week ordinal keeps the weekly cycle aligned to the schedule
    let week_ordinal = (day_ordinal(date) - today_pos) / 7;
    week_ordinal * weekly + prior_days + prior_today
}

/// Preview how a slug resolves against the library for a proposed set of
/// media sources — the SAME matching the schedule generator uses. Returns
/// (file count at best rank, rank name, distinct top dirs with counts).
/// More than one dir means the slug is ambiguous.
pub fn preview_slug_matches(
    media: &[MediaItem],
    sources: &[crate::core::media::MediaSource],
    slug: &str,
) -> (usize, String, Vec<(String, usize)>) {
    let slug = normalize_show_name(slug);
    if slug.is_empty() {
        return (0, "miss".into(), Vec::new());
    }

    let mut best_rank = usize::MAX;
    let mut matched: Vec<(usize, &MediaItem)> = Vec::new();
    // Playlist sources parsed inline (preview is a config-API call)
    let playlist_sets: std::collections::HashMap<_, _> = sources
        .iter()
        .filter(|s| s.is_playlist())
        .map(|s| (s.path.clone(), s.playlist_basenames()))
        .collect();
    let in_src = |src: &crate::core::media::MediaSource, item: &MediaItem| -> bool {
        if let Some(names) = playlist_sets.get(&src.path) {
            let under = src
                .path
                .parent()
                .map(|p| item.path.starts_with(p))
                .unwrap_or(false);
            let named = item
                .path
                .file_name()
                .map(|f| names.contains(&f.to_string_lossy().to_lowercase()))
                .unwrap_or(false);
            under && named && !src.is_excluded(&item.path)
        } else {
            item.path.starts_with(&src.path) && !src.is_excluded(&item.path)
        }
    };
    for item in media {
        let in_view = sources.iter().any(|src| in_src(src, item));
        if !in_view {
            continue;
        }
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
    if matched.is_empty() {
        return (0, "miss".into(), Vec::new());
    }

    let mut dirs: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut files = 0usize;
    for (rank, item) in matched {
        if rank != best_rank {
            continue;
        }
        files += 1;
        let top = sources
            .iter()
            .find(|src| item.path.starts_with(&src.path))
            .and_then(|src| item.path.strip_prefix(&src.path).ok())
            .and_then(|rel| rel.components().next())
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .unwrap_or_else(|| "?".into());
        *dirs.entry(top).or_insert(0) += 1;
    }
    let mut dirs: Vec<(String, usize)> = dirs.into_iter().collect();
    dirs.sort_by_key(|a| std::cmp::Reverse(a.1));
    let rank_name = match best_rank {
        0 => "exact",
        1 => "prefix",
        _ => "contains",
    };
    (files, rank_name.to_string(), dirs)
}

/// Normalize a show name or path component for slug comparison:
/// lowercase, non-alphanumeric runs collapsed to single hyphens, trimmed.
/// "Some Show" and "some-show" both normalize to "some-show".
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
            template: ScheduleTemplate::Marathon {
                block_duration,
                order: crate::core::channel::MarathonOrder::Rotate,
            },
            media_sources: vec![MediaSource {
                path: PathBuf::from("/test/media"),
                recursive: true,
                patterns: vec!["*.mkv".to_string()],
                exclude: Vec::new(),
            }],
            commercial_config: CommercialConfig::default(),
            timing: TimingConfig::default(),
            mature: false,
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
                block_dur,
                media_dur,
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
        assert_eq!(normalize_show_name("Some Show"), "some-show");
        assert_eq!(normalize_show_name("some-show"), "some-show");
        assert_eq!(normalize_show_name("Detective IX (2)"), "detective-ix-2");
        assert_eq!(
            normalize_show_name("Miss Placeholder's Night Shift"),
            "miss-placeholder-s-night-shift"
        );
        assert_eq!(normalize_show_name("  __  "), "");
    }

    fn make_serialized_channel(schedule: Vec<(Weekday, Vec<&str>)>) -> Channel {
        Channel {
            id: ChannelId::new("test-serialized"),
            name: "Test Serialized".to_string(),
            template: ScheduleTemplate::Serialized {
                block_duration: Some(Duration::minutes(30)),
                schedule_start: None,
                schedule: schedule
                    .into_iter()
                    .map(|(d, s)| (d, s.into_iter().map(String::from).collect()))
                    .collect(),
            },
            media_sources: vec![MediaSource {
                path: PathBuf::from("/test/media"),
                recursive: true,
                patterns: vec!["*.mkv".to_string()],
                exclude: Vec::new(),
            }],
            commercial_config: CommercialConfig::default(),
            timing: TimingConfig::default(),
            mature: false,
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

    fn make_auto_serialized(schedule: Vec<(Weekday, Vec<&str>)>, with_pool: bool) -> Channel {
        let mut ch = make_serialized_channel(schedule);
        if let ScheduleTemplate::Serialized { block_duration, .. } = &mut ch.template {
            *block_duration = None;
        }
        if with_pool {
            ch.commercial_config.pools = vec![crate::core::channel::CommercialPool {
                path: PathBuf::from("/test/bumps"),
                weight: 1.0,
                tags: vec![],
            }];
            ch.media_sources.push(MediaSource {
                path: PathBuf::from("/test/bumps"),
                recursive: true,
                patterns: vec![],
                exclude: Vec::new(),
            });
        }
        ch
    }

    #[test]
    fn test_auto_chain_is_contiguous_no_dead_air() {
        let channel =
            make_auto_serialized(vec![(Weekday::Sunday, vec!["show-a", "show-b"])], false);
        let media = vec![
            make_episode_at("/test/media/Show A/a1.mkv", 1400),
            make_episode_at("/test/media/Show B/b1.mkv", 1700),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);
        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        assert!(!blocks.is_empty());
        assert_eq!(blocks[0].start_time, start);
        for w in blocks.windows(2) {
            assert_eq!(
                w[0].end_time, w[1].start_time,
                "blocks must chain with no dead air"
            );
        }
        // Every block is sized to its media, not a fixed grid
        for b in &blocks {
            assert_eq!(b.end_time - b.start_time, b.primary_media.duration);
        }
    }

    #[test]
    fn test_auto_chain_inserts_one_bump_between_programs() {
        let channel = make_auto_serialized(vec![(Weekday::Sunday, vec!["show-a", "show-b"])], true);
        let media = vec![
            make_episode_at("/test/media/Show A/a1.mkv", 1400),
            make_episode_at("/test/media/Show B/b1.mkv", 1700),
            make_episode_at("/test/bumps/bump1.mp4", 15),
            make_episode_at("/test/bumps/bump2.mp4", 12),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);
        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        // Chain alternates program, bump, program, bump...
        let is_bump = |b: &ScheduleBlock| b.primary_media.path.starts_with("/test/bumps");
        assert!(!is_bump(&blocks[0]), "chain starts with a program");
        for w in blocks.windows(2) {
            assert_eq!(w[0].end_time, w[1].start_time, "contiguous with bumps");
            assert!(
                !(is_bump(&w[0]) && is_bump(&w[1])),
                "never two bumps in a row"
            );
        }
        assert!(blocks.iter().any(is_bump), "bumps present");

        // Deterministic: regeneration yields the identical chain
        let again = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();
        assert_eq!(blocks.len(), again.len());
        for (a, b) in blocks.iter().zip(again.iter()) {
            assert_eq!(a.start_time, b.start_time);
            assert_eq!(a.primary_media.path, b.primary_media.path);
        }
    }

    #[test]
    fn test_auto_chain_skips_unresolvable_entry_without_gap() {
        let channel = make_auto_serialized(
            vec![(Weekday::Sunday, vec!["show-a", "no-such-show", "show-b"])],
            false,
        );
        let media = vec![
            make_episode_at("/test/media/Show A/a1.mkv", 1400),
            make_episode_at("/test/media/Show B/b1.mkv", 1700),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);
        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        // The bad entry is skipped in-place: chain stays contiguous
        for w in blocks.windows(2) {
            assert_eq!(w[0].end_time, w[1].start_time);
        }
        // Both resolvable shows still air
        assert!(blocks
            .iter()
            .any(|b| b.primary_media.path.to_string_lossy().contains("Show A")));
        assert!(blocks
            .iter()
            .any(|b| b.primary_media.path.to_string_lossy().contains("Show B")));
    }

    #[test]
    fn test_auto_chain_bumps_are_show_affine() {
        // Pool: a bump for a show NOT at any junction (panel show), one for
        // the next show, and a generic. The wrong-show bump must never air.
        let mut channel =
            make_auto_serialized(vec![(Weekday::Sunday, vec!["show-a", "show-b"])], true);
        channel.commercial_config.show_aliases = Default::default();
        let media = vec![
            make_episode_at("/test/media/Show A/a1.mkv", 1400),
            make_episode_at("/test/media/Show B/b1.mkv", 1700),
            make_episode_at("/test/media/Panel Show/d1.mkv", 1400), // library only
            make_episode_at("/test/bumps/Panel_Show_Up_Next.mp4", 15),
            make_episode_at("/test/bumps/Show_B_Coming_Up.mp4", 12),
            make_episode_at("/test/bumps/Generic_Bump.mp4", 10),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);
        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        let bump_names: Vec<String> = blocks
            .iter()
            .filter(|b| b.primary_media.path.starts_with("/test/bumps"))
            .map(|b| b.primary_media.path.to_string_lossy().to_string())
            .collect();
        assert!(!bump_names.is_empty(), "bumps should air");
        // HARD RULE: the Panel Show bump references a show never adjacent
        assert!(
            bump_names.iter().all(|n| !n.contains("Panel_Show")),
            "wrong-show bump aired: {:?}",
            bump_names
        );
        // Junctions INTO show-b should prefer the Show B bump
        for w in blocks.windows(3) {
            let is_bump = |b: &ScheduleBlock| b.primary_media.path.starts_with("/test/bumps");
            if !is_bump(&w[0])
                && is_bump(&w[1])
                && !is_bump(&w[2])
                && w[2].primary_media.path.to_string_lossy().contains("Show B")
            {
                assert!(
                    w[1].primary_media.path.to_string_lossy().contains("Show_B"),
                    "junction into Show B did not prefer its affine bump"
                );
            }
        }
    }

    #[test]
    fn test_source_exclude_narrows_channel_view() {
        // The franchise dir contains classic episodes AND a modern series;
        // the exclude keeps the modern one off this channel entirely.
        let mut channel = make_serialized_channel(vec![(Weekday::Sunday, vec!["some-show"])]);
        channel.media_sources[0].exclude = vec!["Some Show Reboot".to_string()];
        let media = vec![
            make_episode_at("/test/media/some-show/some-show.01.avi", 1400),
            make_episode_at("/test/media/some-show/Some Show Reboot/ep1.mkv", 1400),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);
        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();
        assert!(!blocks.is_empty());
        assert!(blocks
            .iter()
            .all(|b| !b.primary_media.path.to_string_lossy().contains("Reboot")));
    }

    #[test]
    fn test_slug_matches_spaced_directory_name() {
        // "some-show" slug must match ".../Some Show/..." on disk
        let channel = make_serialized_channel(vec![(Weekday::Sunday, vec!["some-show"])]);
        let media = vec![
            make_episode_at("/test/media/Some Show/Some Show - 01.mkv", 1400),
            make_episode_at("/test/media/Other Show/Other Show - 01.mkv", 1400),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // a Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        assert!(blocks.iter().all(|b| b
            .primary_media
            .path
            .to_string_lossy()
            .contains("Some Show")));
    }

    #[test]
    fn test_slug_prefers_exact_directory_over_superstring() {
        // "show" must select the "Show" show, not "Show Sequel"
        let channel = make_serialized_channel(vec![(Weekday::Sunday, vec!["show"])]);
        let media = vec![
            make_episode_at("/test/media/Show Sequel/Show Sequel - 01.mkv", 1400),
            make_episode_at("/test/media/Show/Show - 01.mkv", 1400),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap();
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        assert!(blocks
            .iter()
            .all(|b| b.primary_media.path.to_string_lossy().contains("/Show/")));
    }

    #[test]
    fn test_serialized_airings_advance_episodes() {
        // Two airings back-to-back in one day: second airing = next episode
        let channel =
            make_serialized_channel(vec![(Weekday::Sunday, vec!["show-four", "show-four"])]);
        let media = vec![
            make_episode_at("/test/media/Show Four/Show Four - 01.mkv", 1400),
            make_episode_at("/test/media/Show Four/Show Four - 02.mkv", 1400),
            make_episode_at("/test/media/Show Four/Show Four - 03.mkv", 1400),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        // Progression is phase-free (epoch-anchored): assert the second airing
        // is the episode cyclically after the first, not any absolute episode.
        let eps = ["01", "02", "03"];
        let ep_of = |b: &ScheduleBlock| {
            let p = b.primary_media.path.to_string_lossy().to_string();
            eps.iter()
                .position(|e| p.contains(&format!("- {}.mkv", e)))
                .unwrap()
        };
        let first = ep_of(&blocks[0]);
        let second = ep_of(&blocks[1]);
        assert_eq!(
            second,
            (first + 1) % eps.len(),
            "second airing should be the next episode after {}",
            eps[first]
        );
    }

    #[test]
    fn test_serialized_airings_advance_across_weeks() {
        let channel = make_serialized_channel(vec![(Weekday::Sunday, vec!["show-four"])]);
        let media = vec![
            make_episode_at("/test/media/Show Four/Show Four - 01.mkv", 1400),
            make_episode_at("/test/media/Show Four/Show Four - 02.mkv", 1400),
            make_episode_at("/test/media/Show Four/Show Four - 03.mkv", 1400),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let week1 = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // Sunday
        let week2 = Utc.with_ymd_and_hms(2026, 2, 15, 0, 0, 0).unwrap(); // next Sunday
        let id = ChannelId::new("test-serialized");
        let b1 = generator.generate_day_schedule(&id, week1).unwrap();
        let b2 = generator.generate_day_schedule(&id, week2).unwrap();

        // One airing per week over 3 episodes: next week must be the next episode
        let eps = ["01", "02", "03"];
        let ep_of = |b: &ScheduleBlock| {
            let p = b.primary_media.path.to_string_lossy().to_string();
            eps.iter()
                .position(|e| p.contains(&format!("- {}.mkv", e)))
                .unwrap()
        };
        let e1 = ep_of(&b1[0]);
        let e2 = ep_of(&b2[0]);
        assert_eq!(
            e2,
            (e1 + 1) % eps.len(),
            "week 2 should air the episode after {}",
            eps[e1]
        );
    }

    /// Auto chains wrap the lineup all day; every wrap must advance each
    /// show one episode (#210). Fixture: 3 shows, 5 episodes each, all
    /// 1800 s, so one wrap is exactly 5400 s and the day is exactly 16
    /// wraps of 48 blocks.
    fn wrap_fixture() -> (Vec<(Weekday, Vec<&'static str>)>, Vec<MediaItem>) {
        let lineup = vec![
            (Weekday::Sunday, vec!["show-a", "show-b", "show-c"]),
            (Weekday::Monday, vec!["show-a", "show-b", "show-c"]),
        ];
        let mut media = Vec::new();
        for show in ["Show A", "Show B", "Show C"] {
            for ep in 1..=5 {
                media.push(make_episode_at(
                    &format!("/test/media/{show}/{show} - 0{ep}.mkv"),
                    1800,
                ));
            }
        }
        (lineup, media)
    }

    fn wrap_ep_of(b: &ScheduleBlock) -> usize {
        let p = b.primary_media.path.to_string_lossy().to_string();
        (1..=5)
            .position(|e| p.contains(&format!("- 0{e}.mkv")))
            .unwrap()
    }

    #[test]
    fn test_auto_serialized_wraps_advance_episodes() {
        let (lineup, media) = wrap_fixture();
        let channel = make_auto_serialized(lineup, false);
        let generator = ScheduleGenerator::new(vec![channel], media);
        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        assert_eq!(blocks.len(), 48, "16 exact wraps of a 3-entry lineup");
        // Consecutive airings of the same show sit 3 blocks apart; each must
        // be the next episode, for every show, across several wraps.
        for slot in 0..9 {
            let this = wrap_ep_of(&blocks[slot]);
            let next = wrap_ep_of(&blocks[slot + 3]);
            assert_eq!(
                next,
                (this + 1) % 5,
                "slot {} airs episode {}, the next airing must advance",
                slot,
                this + 1
            );
        }
    }

    #[test]
    fn test_auto_serialized_continues_across_days() {
        let (lineup, media) = wrap_fixture();
        let channel = make_auto_serialized(lineup, false);
        let generator = ScheduleGenerator::new(vec![channel], media);
        let id = ChannelId::new("test-serialized");
        let sunday = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap();
        let monday = Utc.with_ymd_and_hms(2026, 2, 9, 0, 0, 0).unwrap();
        let b1 = generator.generate_day_schedule(&id, sunday).unwrap();
        let b2 = generator.generate_day_schedule(&id, monday).unwrap();

        // Sunday airs each show 16 times (exact durations make the stride
        // estimate exact): Monday's first airing continues at Sunday + 16.
        let e1 = wrap_ep_of(&b1[0]);
        let e2 = wrap_ep_of(&b2[0]);
        assert_eq!(
            e2,
            (e1 + 16) % 5,
            "Monday must continue after Sunday's 16 airings"
        );
        // Which is exactly one past Sunday's LAST airing of the same show.
        let last_sunday = wrap_ep_of(&b1[45]);
        assert_eq!(e2, (last_sunday + 1) % 5, "no replay across the boundary");
    }

    #[test]
    fn test_fixed_grid_wraps_stay_reruns() {
        // Fixed grids keep wrap-as-rerun semantics: a 1-entry Sunday lineup
        // on a 30 m grid airs the SAME episode all day (early-morning reruns
        // documented in the example config), advancing only across days.
        let channel = make_serialized_channel(vec![(Weekday::Sunday, vec!["show-a"])]);
        let media: Vec<MediaItem> = (1..=5)
            .map(|ep| make_episode_at(&format!("/test/media/Show A/Show A - 0{ep}.mkv"), 1800))
            .collect();
        let generator = ScheduleGenerator::new(vec![channel], media);
        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        assert!(blocks.len() >= 4);
        let first = blocks[0].primary_media.path.clone();
        for b in &blocks[1..4] {
            assert_eq!(
                b.primary_media.path, first,
                "fixed-grid wraps are reruns, not new airings"
            );
        }
    }

    #[test]
    fn test_anchored_slot_shifts_day_boundary() {
        use chrono::{NaiveDate, NaiveTime};

        let anchor = NaiveTime::from_hms_opt(7, 0, 0).unwrap();
        let block = Some(1800i64); // 30m

        // Sunday 08:00 with a 07:00 anchor = Sunday's slot 2
        let sun_morning = NaiveDate::from_ymd_opt(2026, 2, 8)
            .unwrap()
            .and_hms_opt(8, 0, 0)
            .unwrap();
        let (wd, slot, date) = anchored_slot(sun_morning, anchor, block, 0);
        assert_eq!(wd, Weekday::Sunday);
        assert_eq!(slot, 2);
        assert_eq!(date, NaiveDate::from_ymd_opt(2026, 2, 8).unwrap());

        // Monday 03:00 with a 07:00 anchor is still SUNDAY's broadcast day
        // (overnight tail), at slot 40 (20h after the anchor)
        let mon_overnight = NaiveDate::from_ymd_opt(2026, 2, 9)
            .unwrap()
            .and_hms_opt(3, 0, 0)
            .unwrap();
        let (wd, slot, date) = anchored_slot(mon_overnight, anchor, block, 0);
        assert_eq!(wd, Weekday::Sunday);
        assert_eq!(slot, 40);
        assert_eq!(date, NaiveDate::from_ymd_opt(2026, 2, 8).unwrap());

        // Exactly at the anchor = slot 0 of the new broadcast day
        let mon_anchor = NaiveDate::from_ymd_opt(2026, 2, 9)
            .unwrap()
            .and_hms_opt(7, 0, 0)
            .unwrap();
        let (wd, slot, _) = anchored_slot(mon_anchor, anchor, block, 0);
        assert_eq!(wd, Weekday::Monday);
        assert_eq!(slot, 0);
    }

    #[test]
    fn test_schedule_start_parses_from_yaml() {
        let yaml = r#"
type: serialized
block_duration: "30m"
schedule_start: "07:00"
schedule:
  monday: ["show-a"]
"#;
        let template: ScheduleTemplate = serde_yaml::from_str(yaml).unwrap();
        match template {
            ScheduleTemplate::Serialized { schedule_start, .. } => {
                assert_eq!(
                    schedule_start,
                    Some(chrono::NaiveTime::from_hms_opt(7, 0, 0).unwrap())
                );
            }
            _ => panic!("expected serialized template"),
        }
    }

    #[test]
    fn test_unresolvable_slot_skipped_not_fatal() {
        // A slug with no matching media must not abort the whole day
        let channel =
            make_serialized_channel(vec![(Weekday::Sunday, vec!["show-four", "no-such-show"])]);
        let media = vec![
            make_episode_at("/test/media/Show Four/Show Four - 01.mkv", 1400),
            make_episode_at("/test/media/Show Four/Show Four - 02.mkv", 1400),
        ];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap();
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("test-serialized"), start)
            .unwrap();

        // Half the slots resolve (show-four), half are skipped (no-such-show)
        assert!(!blocks.is_empty());
        assert!(blocks.iter().all(|b| b
            .primary_media
            .path
            .to_string_lossy()
            .contains("Show Four")));
        // Skipped slots leave gaps: fewer than the full 48 blocks
        assert!(
            blocks.len() < 48,
            "expected skipped slots, got {}",
            blocks.len()
        );
    }

    #[test]
    fn test_all_slots_unresolvable_errors() {
        let channel = make_serialized_channel(vec![(Weekday::Sunday, vec!["no-such-show"])]);
        let media = vec![make_episode_at(
            "/test/media/Show Four/Show Four - 01.mkv",
            1400,
        )];
        let generator = ScheduleGenerator::new(vec![channel], media);

        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap();
        let result = generator.generate_day_schedule(&ChannelId::new("test-serialized"), start);
        assert!(result.is_err(), "an entirely unresolvable day should error");
    }

    #[test]
    fn test_marathon_continues_across_days() {
        // Consecutive days must not both start at the first episode
        let channel = make_marathon_channel(Some(Duration::minutes(30)));
        let media: Vec<_> = (1..=99)
            .map(|i| make_episode(&format!("ep{:02}", i), 1470))
            .collect();
        let generator = ScheduleGenerator::new(vec![channel], media);

        let day1 = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap();
        let day2 = Utc.with_ymd_and_hms(2026, 2, 9, 0, 0, 0).unwrap();
        let id = ChannelId::new("test-marathon");
        let b1 = generator.generate_day_schedule(&id, day1).unwrap();
        let b2 = generator.generate_day_schedule(&id, day2).unwrap();

        assert_ne!(
            b1[0].primary_media.path, b2[0].primary_media.path,
            "consecutive days started at the same episode"
        );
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
            assert_eq!(
                block_dur, 1800,
                "Fixed block should be 30m (1800s), got {}s",
                block_dur
            );
        }
    }

    #[test]
    fn test_playlist_duplicate_basenames_resolve_within_source() {
        // #100: two library items share a basename in different trees; a
        // playlist must resolve to the one under ITS OWN tree, exactly as
        // the pre-index full scan did.
        use std::io::Write;
        let dir = std::env::temp_dir().join("whatson-dupe-base-test");
        let lib_a = dir.join("tree-a");
        let lib_b = dir.join("tree-b");
        std::fs::create_dir_all(&lib_a).unwrap();
        std::fs::create_dir_all(&lib_b).unwrap();
        let pl = lib_b.join("Curated.m3u");
        let mut f = std::fs::File::create(&pl).unwrap();
        writeln!(f, "ep01.mkv").unwrap();
        drop(f);

        let mk = |p: &std::path::Path| {
            MediaItem::new(
                crate::core::types::MediaId::new(p.to_string_lossy()),
                p.to_path_buf(),
                chrono::Duration::seconds(60),
                crate::core::types::MediaType::Video,
            )
        };
        let media = vec![mk(&lib_a.join("ep01.mkv")), mk(&lib_b.join("ep01.mkv"))];

        let mut ch = Channel::new(
            crate::core::types::ChannelId("dupe".to_string()),
            "Dupe",
            crate::core::channel::ScheduleTemplate::Marathon {
                block_duration: None,
                order: crate::core::channel::MarathonOrder::Listed,
            },
        );
        ch.media_sources = vec![crate::core::media::MediaSource {
            path: pl.clone(),
            recursive: true,
            patterns: Vec::new(),
            exclude: Vec::new(),
        }];

        let generator = ScheduleGenerator::new(vec![ch.clone()], media);
        let src = &ch.media_sources[0];
        let eps = generator.playlist_ordered_items(src);
        assert_eq!(eps.len(), 1);
        assert!(
            eps[0].path.starts_with(&lib_b),
            "resolved outside the playlist's tree: {:?}",
            eps[0].path
        );
        let _ = std::fs::remove_file(&pl);
    }

    #[test]
    fn test_unreferenced_playlist_detected_for_serialized_channel() {
        use crate::core::channel::ScheduleTemplate;
        use std::collections::HashMap;
        // Schedule references shows by slug; the playlist file is named
        // something else entirely — the two never connect.
        let mut schedule = HashMap::new();
        schedule.insert(
            crate::core::types::Weekday::Monday,
            vec!["some-show".to_string(), "other-show".to_string()],
        );
        let mut ch = Channel::new(
            crate::core::types::ChannelId("family".to_string()),
            "Family",
            ScheduleTemplate::Serialized {
                block_duration: None,
                schedule_start: None,
                schedule,
            },
        );
        ch.media_sources = vec![crate::core::media::MediaSource {
            path: std::path::PathBuf::from("/lib/Curated & Mix.mpcpl"),
            recursive: true,
            patterns: Vec::new(),
            exclude: Vec::new(),
        }];
        let missing = ScheduleGenerator::unreferenced_playlists(&ch);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].0, "Curated & Mix.mpcpl");
        assert_eq!(missing[0].1, "curated-mix");

        // Renaming the playlist to a scheduled slug clears it
        ch.media_sources[0].path = std::path::PathBuf::from("/lib/Some Show.mpcpl");
        assert!(ScheduleGenerator::unreferenced_playlists(&ch).is_empty());
        // ...as does scheduling the playlist's own slug
        ch.media_sources[0].path = std::path::PathBuf::from("/lib/Curated & Mix.mpcpl");
        if let ScheduleTemplate::Serialized { schedule, .. } = &mut ch.template {
            schedule
                .get_mut(&crate::core::types::Weekday::Monday)
                .unwrap()
                .push("curated-mix".to_string());
        }
        assert!(ScheduleGenerator::unreferenced_playlists(&ch).is_empty());
    }

    #[test]
    fn test_playlist_airs_as_pseudo_show_in_playlist_order() {
        // #69: a serialized lineup references a playlist by its normalized
        // file stem; entries air in PLAYLIST order (not path order),
        // advancing per airing like show episodes.
        let dir = std::env::temp_dir().join("whatson-test-pl-69");
        std::fs::create_dir_all(&dir).unwrap();
        let pl = dir.join("Roadtrip Mix.m3u");
        // Counter-alphabetical on purpose: path order would be a, b, c
        std::fs::write(
            &pl,
            "C:\\stuff\\b-song.mkv\n/old/box/c-song.mkv\na-song.mkv\n",
        )
        .unwrap();

        let mut ch = make_serialized_channel(vec![(Weekday::Sunday, vec!["roadtrip-mix"])]);
        ch.media_sources = vec![MediaSource {
            path: pl.clone(),
            recursive: true,
            patterns: Vec::new(),
            exclude: Vec::new(),
        }];
        // Indexed media live under the playlist's directory tree
        let media = vec![
            make_episode_at(dir.join("a-song.mkv").to_str().unwrap(), 1400),
            make_episode_at(dir.join("b-song.mkv").to_str().unwrap(), 1400),
            make_episode_at(dir.join("c-song.mkv").to_str().unwrap(), 1400),
        ];
        let generator = ScheduleGenerator::new(vec![ch.clone()], media);

        let seq: Vec<String> = (0..4)
            .map(|airing| {
                generator
                    .find_media_by_show(&ch, "roadtrip-mix", airing)
                    .unwrap()
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(
            seq,
            vec!["b-song.mkv", "c-song.mkv", "a-song.mkv", "b-song.mkv"],
            "playlist order with wrap, not path order"
        );

        // A slug that names no playlist still resolves the normal way
        assert!(generator.playlist_show_episodes(&ch, "some-show").is_none());
        let _ = std::fs::remove_file(&pl);
    }

    #[test]
    fn test_marathon_playlist_plays_full_list_in_order_despite_gaps() {
        // #69 marathon half: intentional gaps in entry names (ep02 ep03 ep06
        // ep09 ep10) must NOT shrink or reorder the cycle — next file is the
        // next LIST entry until exhaustion, then wrap to the first.
        let dir = std::env::temp_dir().join("whatson-test-pl-69-marathon");
        std::fs::create_dir_all(&dir).unwrap();
        let pl = dir.join("Gappy Mix.m3u");
        std::fs::write(&pl, "ep02.mkv\nep03.mkv\nep06.mkv\nep09.mkv\nep10.mkv\n").unwrap();

        let mut ch = make_marathon_channel(Some(Duration::minutes(30)));
        ch.media_sources = vec![MediaSource {
            path: pl.clone(),
            recursive: true,
            patterns: Vec::new(),
            exclude: Vec::new(),
        }];
        let media: Vec<MediaItem> = ["ep02", "ep03", "ep06", "ep09", "ep10"]
            .iter()
            .map(|n| make_episode_at(dir.join(format!("{}.mkv", n)).to_str().unwrap(), 1700))
            .collect();
        let generator = ScheduleGenerator::new(vec![ch.clone()], media);
        let date = chrono::NaiveDate::from_ymd_opt(2000, 1, 2).unwrap();

        let seq: Vec<String> = (0..6)
            .map(|slot| {
                generator
                    .find_next_episode(&ch, slot, date)
                    .unwrap()
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        // All five air (no subset loop), in list order rotationally, wrapping
        let names = ["ep02.mkv", "ep03.mkv", "ep06.mkv", "ep09.mkv", "ep10.mkv"];
        let pos: Vec<usize> = names
            .iter()
            .map(|n| seq.iter().position(|x| x == n).expect("every entry airs"))
            .collect();
        for w in 0..names.len() - 1 {
            assert_eq!(
                (pos[w] + 1) % 5,
                pos[w + 1] % 5,
                "list order preserved: {} -> {}",
                names[w],
                names[w + 1]
            );
        }
        assert_eq!(seq[5], seq[0], "cycle wraps to the first entry");
        let _ = std::fs::remove_file(&pl);
    }

    #[test]
    fn test_marathon_listed_order_follows_source_list() {
        use crate::core::channel::{MarathonOrder, ScheduleTemplate};
        // Two sources listed z-dir FIRST: global path sort would put a-dir
        // items before z-dir items; listed order must not.
        let mut ch = make_marathon_channel(Some(Duration::minutes(30)));
        ch.media_sources = vec![
            MediaSource {
                path: PathBuf::from("/test/z-dir"),
                recursive: true,
                patterns: vec!["*.mkv".to_string()],
                exclude: Vec::new(),
            },
            MediaSource {
                path: PathBuf::from("/test/a-dir"),
                recursive: true,
                patterns: vec!["*.mkv".to_string()],
                exclude: Vec::new(),
            },
        ];
        let media = vec![
            make_episode_at("/test/a-dir/ep1.mkv", 1700),
            make_episode_at("/test/z-dir/ep1.mkv", 1700),
            make_episode_at("/test/z-dir/ep2.mkv", 1700),
        ];

        // rotate (historical): global path sort → a-dir first at slot 0
        ch.template = ScheduleTemplate::Marathon {
            block_duration: Some(Duration::minutes(30)),
            order: MarathonOrder::Rotate,
        };
        let generator = ScheduleGenerator::new(vec![ch.clone()], media.clone());
        let date = chrono::NaiveDate::from_ymd_opt(2000, 1, 1).unwrap();
        // day_ordinal * blocks_per_day makes slot 0 land mid-cycle; assert on
        // the SEQUENCE instead: three consecutive slots cycle the sorted pool
        let seq_rotate: Vec<String> = (0..3)
            .map(|i| {
                generator
                    .find_next_episode(&ch, i, date)
                    .unwrap()
                    .path
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();

        // listed: z-dir items must come before a-dir in the cycle
        ch.template = ScheduleTemplate::Marathon {
            block_duration: Some(Duration::minutes(30)),
            order: MarathonOrder::Listed,
        };
        let generator = ScheduleGenerator::new(vec![ch.clone()], media);
        let seq_listed: Vec<String> = (0..3)
            .map(|i| {
                generator
                    .find_next_episode(&ch, i, date)
                    .unwrap()
                    .path
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();

        // The listed cycle, wherever it starts, must order z-dir's two
        // episodes before a-dir's within one wrap.
        let pos = |seq: &[String], p: &str| seq.iter().position(|x| x.contains(p));
        let (z1, z2, a1) = (
            pos(&seq_listed, "z-dir/ep1"),
            pos(&seq_listed, "z-dir/ep2"),
            pos(&seq_listed, "a-dir/ep1"),
        );
        assert!(
            z1.is_some() && z2.is_some() && a1.is_some(),
            "all three air"
        );
        // In a 3-cycle starting at some offset, relative rotational order is
        // preserved: z1 → z2 → a1 → (wrap). Check the rotational successor
        // relation instead of absolute positions.
        let n = seq_listed.len();
        assert_eq!((z1.unwrap() + 1) % n, z2.unwrap(), "z ep1 precedes z ep2");
        assert_eq!((z2.unwrap() + 1) % n, a1.unwrap(), "z-dir precedes a-dir");
        // And rotate's cycle differs (a-dir first in path order)
        let ra = pos(&seq_rotate, "a-dir/ep1").unwrap();
        let rz = pos(&seq_rotate, "z-dir/ep1").unwrap();
        assert_eq!((ra + 1) % n, rz, "rotate keeps global path order");
    }
}

#[cfg(test)]
mod playlist_tests {
    use super::*;
    use crate::core::channel::{Channel, CommercialConfig, ScheduleTemplate};
    use crate::core::media::{MediaItem, MediaSource};
    use crate::core::time::TimingConfig;
    use crate::core::types::{ChannelId, MediaId, MediaType, Weekday};
    use chrono::TimeZone;

    #[test]
    fn test_mpcpl_scopes_channel_to_listed_episodes() {
        // Playlist listing only ep1/ep3 by Windows-authored absolute paths
        let dir = std::env::temp_dir().join("whatson-mpcpl-test");
        std::fs::create_dir_all(&dir).unwrap();
        let pl = dir.join("Curated.mpcpl");
        std::fs::write(
            &pl,
            "MPCPLAYLIST\n1,type,0\n1,filename,E:\\Shows\\at\\ep1.mkv\n2,type,0\n2,filename,E:\\Shows\\at\\EP3.MKV\n",
        )
        .unwrap();

        let channel = Channel {
            id: ChannelId::new("kids-test"),
            name: "Kids Test".into(),
            template: ScheduleTemplate::Serialized {
                block_duration: None,
                schedule_start: None,
                schedule: [(Weekday::Sunday, vec!["at".to_string(), "at".to_string()])]
                    .into_iter()
                    .collect(),
            },
            media_sources: vec![MediaSource::new(pl.clone())],
            commercial_config: CommercialConfig::default(),
            timing: TimingConfig::default(),
            mature: false,
            audio_language: None,
            subtitle_language: None,
            transcode_resolution: None,
        };
        let ep = |name: &str| {
            MediaItem::new(
                MediaId::new(name),
                dir.join("at").join(name),
                chrono::Duration::seconds(700),
                MediaType::Episode,
            )
        };
        // Library holds ep1..ep3; the playlist admits ep1 + ep3 only
        // (case-insensitive: playlist says EP3.MKV, file is ep3.mkv)
        let media = vec![ep("ep1.mkv"), ep("ep2.mkv"), ep("ep3.mkv")];
        let generator = ScheduleGenerator::new(vec![channel], media);
        let start = Utc.with_ymd_and_hms(2026, 2, 8, 0, 0, 0).unwrap(); // Sunday
        let blocks = generator
            .generate_day_schedule(&ChannelId::new("kids-test"), start)
            .unwrap();

        assert!(!blocks.is_empty());
        assert!(
            blocks
                .iter()
                .all(|b| !b.primary_media.path.to_string_lossy().contains("ep2")),
            "unlisted episode aired"
        );
        assert!(blocks
            .iter()
            .any(|b| b.primary_media.path.to_string_lossy().contains("ep1")));
        assert!(blocks
            .iter()
            .any(|b| b.primary_media.path.to_string_lossy().contains("ep3")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
