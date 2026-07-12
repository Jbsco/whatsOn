/*******************************************************************************
 *  Shared State - Shared application state between web and GUI interfaces
 ******************************************************************************/

use crate::core::config::AppConfig;
use crate::core::media::MediaItem;
use crate::core::types::{BlockId, ChannelId};
use crate::indexer::database::MediaDatabase;
use crate::schedule_engine::generator::ScheduleBlock;
use chrono::{DateTime, Duration, Utc};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, RwLock};

/// Channel id reserved for the ad-hoc playlist queue (not a configured channel)
pub const QUEUE_CHANNEL_ID: &str = "queue";

/// Generated schedules keyed by channel_id -> (date_key, blocks)
pub type ScheduleCache = HashMap<String, (String, Vec<ScheduleBlock>)>;

/// Shared application state that both web and GUI can access
#[derive(Clone)]
pub struct SharedAppState {
    /// Application configuration
    pub config: AppConfig,

    /// Database connection
    pub db: MediaDatabase,

    /// Path of the loaded config file (None for in-memory/demo runs) —
    /// the config API writes edits back here.
    pub config_path: Option<std::path::PathBuf>,

    /// Current playback states for all channels
    pub playback_states: Arc<RwLock<HashMap<String, ChannelPlaybackState>>>,

    /// Ad-hoc playlist queue (ephemeral — cleared on restart)
    pub queue: Arc<RwLock<PlaylistQueue>>,

    /// Count of in-flight client stream sessions (active ffmpeg pipes).
    /// Used by deploy tooling to avoid restarting mid-stream.
    pub active_streams: Arc<AtomicUsize>,

    /// Wakes the schedule executor to drop its cache and regenerate from a
    /// fresh DB read — lets a re-index apply live without a service restart.
    pub schedule_refresh: Arc<tokio::sync::Notify>,

    /// Generated schedules keyed by channel_id -> (date_key, blocks). Written
    /// by the executor, read by API handlers (e.g. the guide) so requests
    /// never pay for a full library load + day regeneration.
    pub schedule_cache: Arc<RwLock<ScheduleCache>>,

    /// Broadcast channel for real-time updates
    pub update_tx: broadcast::Sender<StateUpdate>,
}

/// RAII guard: increments the active-stream count on creation and decrements
/// it when dropped (i.e. when the ffmpeg reaper task finishes).
pub struct StreamGuard(Arc<AtomicUsize>);

impl StreamGuard {
    pub fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        StreamGuard(counter)
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// One enqueued item, identified by a stable uid for removal
#[derive(Debug, Clone)]
pub struct QueueItem {
    pub uid: u64,
    pub media: MediaItem,
}

/// The ad-hoc playlist: plays front-to-back on the wall clock, like a
/// channel whose schedule is the queue. Advancement is lazy — `sync()`
/// pops items whose play window has fully elapsed, so any reader gets a
/// consistent "now playing" without a background task.
#[derive(Debug, Default)]
pub struct PlaylistQueue {
    items: VecDeque<QueueItem>,
    /// Wall-clock start of the item at the front of the queue
    current_started: Option<DateTime<Utc>>,
    next_uid: u64,
}

impl PlaylistQueue {
    /// Advance past items whose play window has elapsed
    pub fn sync(&mut self, now: DateTime<Utc>) {
        while let (Some(head), Some(started)) = (self.items.front(), self.current_started) {
            let end = started + head.media.duration.max(Duration::seconds(1));
            if now >= end {
                self.items.pop_front();
                self.current_started = if self.items.is_empty() {
                    None
                } else {
                    Some(end)
                };
            } else {
                break;
            }
        }
        if self.items.is_empty() {
            self.current_started = None;
        }
    }

    /// Append media to the queue; starts playing immediately if idle
    pub fn enqueue(&mut self, media: MediaItem, now: DateTime<Utc>) -> u64 {
        self.sync(now);
        self.next_uid += 1;
        let uid = self.next_uid;
        if self.items.is_empty() {
            self.current_started = Some(now);
        }
        self.items.push_back(QueueItem { uid, media });
        uid
    }

    /// Remove an item by uid. Removing the currently-playing item skips to
    /// the next one (which starts now). Returns false if the uid is unknown.
    pub fn remove(&mut self, uid: u64, now: DateTime<Utc>) -> bool {
        self.sync(now);
        let Some(pos) = self.items.iter().position(|i| i.uid == uid) else {
            return false;
        };
        self.items.remove(pos);
        if pos == 0 {
            self.current_started = if self.items.is_empty() {
                None
            } else {
                Some(now)
            };
        }
        true
    }

    /// Reorder the pending items (everything after the now-playing head) to
    /// match `order` (a list of uids). The head is never moved — it's on
    /// screen. Uids not present are ignored; pending items omitted from
    /// `order` keep their relative order and are appended after the listed
    /// ones. Sending the full desired order makes this idempotent and
    /// robust against races with concurrent add/remove.
    pub fn set_pending_order(&mut self, order: &[u64], now: DateTime<Utc>) {
        self.sync(now);
        if self.items.len() <= 1 {
            return;
        }
        let head = self.items.pop_front().unwrap();
        let mut remaining: Vec<QueueItem> = self.items.drain(..).collect();

        let mut reordered: VecDeque<QueueItem> = VecDeque::with_capacity(remaining.len() + 1);
        reordered.push_back(head);
        for uid in order {
            if let Some(pos) = remaining.iter().position(|i| i.uid == *uid) {
                reordered.push_back(remaining.remove(pos));
            }
        }
        // Any pending item not named in `order` keeps its relative position
        for item in remaining {
            reordered.push_back(item);
        }
        self.items = reordered;
    }

    /// Synthesize a ScheduleBlock for the current item so the queue plays
    /// through the exact same streaming path as configured channels.
    pub fn current_block(&mut self, now: DateTime<Utc>) -> Option<ScheduleBlock> {
        self.sync(now);
        let started = self.current_started?;
        self.items.front().map(|item| ScheduleBlock {
            id: BlockId::generate(),
            channel_id: ChannelId::new(QUEUE_CHANNEL_ID),
            start_time: started,
            end_time: started + item.media.duration.max(Duration::seconds(1)),
            primary_media: item.media.clone(),
            fill_media: Vec::new(),
        })
    }

    /// All queued items in play order (front = now playing)
    pub fn snapshot(&mut self, now: DateTime<Utc>) -> Vec<QueueItem> {
        self.sync(now);
        self.items.iter().cloned().collect()
    }

    /// Wall-clock start of the current item, if playing
    pub fn started_at(&self) -> Option<DateTime<Utc>> {
        self.current_started
    }
}

/// Playback state for a single channel
#[derive(Debug, Clone)]
pub struct ChannelPlaybackState {
    pub channel_id: String,
    pub current_block: Option<ScheduleBlock>,
    pub playback_position: chrono::Duration,
    pub is_playing: bool,
    pub last_updated: DateTime<Utc>,
}

/// State update events broadcast to all listeners
#[derive(Debug, Clone)]
pub enum StateUpdate {
    /// Playback started on a channel
    PlaybackStarted {
        channel_id: String,
        block: Box<ScheduleBlock>,
    },

    /// Playback position updated
    PositionUpdated {
        channel_id: String,
        position: chrono::Duration,
    },

    /// Playback paused
    PlaybackPaused { channel_id: String },

    /// Playback resumed
    PlaybackResumed { channel_id: String },

    /// Schedule regenerated
    ScheduleUpdated { channel_id: String },

    /// Media indexed
    MediaIndexed { count: usize },
}

impl SharedAppState {
    /// Create new shared state
    pub fn new(config: AppConfig, db: MediaDatabase) -> Self {
        let (update_tx, _) = broadcast::channel(100);

        Self {
            config,
            db,
            config_path: None,
            playback_states: Arc::new(RwLock::new(HashMap::new())),
            queue: Arc::new(RwLock::new(PlaylistQueue::default())),
            active_streams: Arc::new(AtomicUsize::new(0)),
            schedule_refresh: Arc::new(tokio::sync::Notify::new()),
            schedule_cache: Arc::new(RwLock::new(HashMap::new())),
            update_tx,
        }
    }

    /// Number of client stream sessions currently in flight
    pub fn active_stream_count(&self) -> usize {
        self.active_streams.load(Ordering::SeqCst)
    }

    /// Ask the executor to regenerate schedules from a fresh DB read (e.g.
    /// after a re-index). Buffered: a request made while the executor is busy
    /// is honored on its next wait.
    pub fn request_schedule_refresh(&self) {
        self.schedule_refresh.notify_one();
    }

    /// Get playback state for a channel
    pub async fn get_playback_state(&self, channel_id: &str) -> Option<ChannelPlaybackState> {
        let states = self.playback_states.read().await;
        states.get(channel_id).cloned()
    }

    /// Update playback state for a channel
    pub async fn update_playback_state(&self, state: ChannelPlaybackState) {
        let mut states = self.playback_states.write().await;
        states.insert(state.channel_id.clone(), state);
    }

    /// Subscribe to state updates
    pub fn subscribe(&self) -> broadcast::Receiver<StateUpdate> {
        self.update_tx.subscribe()
    }

    /// Broadcast a state update
    pub fn broadcast(&self, update: StateUpdate) {
        let _ = self.update_tx.send(update);
    }

    /// Get all channel states
    pub async fn get_all_states(&self) -> HashMap<String, ChannelPlaybackState> {
        self.playback_states.read().await.clone()
    }
}

/// Schedule engine that updates shared state
pub struct SharedScheduleEngine {
    state: SharedAppState,
}

impl SharedScheduleEngine {
    pub fn new(state: SharedAppState) -> Self {
        Self { state }
    }

    /// Start playback on a channel
    pub async fn start_playback(&self, channel_id: &str, block: ScheduleBlock) {
        let playback_state = ChannelPlaybackState {
            channel_id: channel_id.to_string(),
            current_block: Some(block.clone()),
            playback_position: chrono::Duration::zero(),
            is_playing: true,
            last_updated: Utc::now(),
        };

        self.state.update_playback_state(playback_state).await;
        self.state.broadcast(StateUpdate::PlaybackStarted {
            channel_id: channel_id.to_string(),
            block: Box::new(block),
        });
    }

    /// Update playback position
    pub async fn update_position(&self, channel_id: &str, position: chrono::Duration) {
        if let Some(mut state) = self.state.get_playback_state(channel_id).await {
            state.playback_position = position;
            state.last_updated = Utc::now();
            self.state.update_playback_state(state).await;

            self.state.broadcast(StateUpdate::PositionUpdated {
                channel_id: channel_id.to_string(),
                position,
            });
        }
    }

    /// Pause playback
    pub async fn pause_playback(&self, channel_id: &str) {
        if let Some(mut state) = self.state.get_playback_state(channel_id).await {
            state.is_playing = false;
            state.last_updated = Utc::now();
            self.state.update_playback_state(state).await;

            self.state.broadcast(StateUpdate::PlaybackPaused {
                channel_id: channel_id.to_string(),
            });
        }
    }

    /// Resume playback
    pub async fn resume_playback(&self, channel_id: &str) {
        if let Some(mut state) = self.state.get_playback_state(channel_id).await {
            state.is_playing = true;
            state.last_updated = Utc::now();
            self.state.update_playback_state(state).await;

            self.state.broadcast(StateUpdate::PlaybackResumed {
                channel_id: channel_id.to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::{MediaId, MediaType};
    use std::path::PathBuf;

    fn item(name: &str, secs: i64) -> MediaItem {
        MediaItem::new(
            MediaId::new(name),
            PathBuf::from(format!("/test/{}.mkv", name)),
            Duration::seconds(secs),
            MediaType::Episode,
        )
    }

    #[test]
    fn test_stream_guard_tracks_active_count() {
        let counter = Arc::new(AtomicUsize::new(0));
        assert_eq!(counter.load(Ordering::SeqCst), 0);

        let g1 = StreamGuard::new(counter.clone());
        let g2 = StreamGuard::new(counter.clone());
        assert_eq!(counter.load(Ordering::SeqCst), 2);

        drop(g1);
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        drop(g2);
        assert_eq!(counter.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn test_queue_plays_in_order_on_wall_clock() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        q.enqueue(item("a", 100), t0);
        q.enqueue(item("b", 200), t0);

        // During item a
        let block = q.current_block(t0 + Duration::seconds(50)).unwrap();
        assert_eq!(block.primary_media.id.0, "a");

        // After a's window: b is playing, started exactly at a's end
        let block = q.current_block(t0 + Duration::seconds(150)).unwrap();
        assert_eq!(block.primary_media.id.0, "b");
        assert_eq!(block.start_time, t0 + Duration::seconds(100));

        // After everything: empty
        assert!(q.current_block(t0 + Duration::seconds(301)).is_none());
        assert!(q.snapshot(t0 + Duration::seconds(301)).is_empty());
    }

    #[test]
    fn test_queue_remove_head_skips() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        let a = q.enqueue(item("a", 100), t0);
        q.enqueue(item("b", 200), t0);

        // Remove the playing item: b starts immediately
        let t1 = t0 + Duration::seconds(10);
        assert!(q.remove(a, t1));
        let block = q.current_block(t1).unwrap();
        assert_eq!(block.primary_media.id.0, "b");
        assert_eq!(block.start_time, t1);
    }

    #[test]
    fn test_queue_remove_pending_leaves_current_untouched() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        q.enqueue(item("a", 100), t0);
        let b = q.enqueue(item("b", 200), t0);
        let t1 = t0 + Duration::seconds(10);
        assert!(q.remove(b, t1));
        let block = q.current_block(t1).unwrap();
        assert_eq!(block.primary_media.id.0, "a");
        assert_eq!(block.start_time, t0);
        assert!(!q.remove(999, t1), "unknown uid should return false");
    }

    #[test]
    fn test_reorder_pending_preserves_head() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        q.enqueue(item("a", 100), t0); // head, uid 1
        let b = q.enqueue(item("b", 100), t0); // uid 2
        let c = q.enqueue(item("c", 100), t0); // uid 3
        let d = q.enqueue(item("d", 100), t0); // uid 4

        // Reverse the pending order: [d, c, b]
        q.set_pending_order(&[d, c, b], t0 + Duration::seconds(5));
        let snap = q.snapshot(t0 + Duration::seconds(5));
        let ids: Vec<_> = snap.iter().map(|i| i.media.id.0.as_str()).collect();
        assert_eq!(
            ids,
            vec!["a", "d", "c", "b"],
            "head stays, pending reversed"
        );
    }

    #[test]
    fn test_reorder_ignores_unknown_and_appends_omitted() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        q.enqueue(item("a", 100), t0); // head
        let b = q.enqueue(item("b", 100), t0);
        let c = q.enqueue(item("c", 100), t0);
        q.enqueue(item("d", 100), t0); // uid 4, omitted from order

        // Only name c then b (plus a bogus uid); d must land after them
        q.set_pending_order(&[c, 999, b], t0);
        let ids: Vec<_> = q
            .snapshot(t0)
            .iter()
            .map(|i| i.media.id.0.clone())
            .collect();
        assert_eq!(ids, vec!["a", "c", "b", "d"]);
    }

    #[test]
    fn test_enqueue_to_idle_queue_starts_now() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        q.enqueue(item("a", 30), t0);
        // let it finish, then enqueue again much later
        let t1 = t0 + Duration::seconds(500);
        q.enqueue(item("b", 30), t1);
        let block = q.current_block(t1 + Duration::seconds(5)).unwrap();
        assert_eq!(block.primary_media.id.0, "b");
        assert_eq!(block.start_time, t1);
    }

    #[tokio::test]
    async fn test_shared_state_creation() {
        // Would need mock config and db for full test
        // This is a placeholder
    }
}
