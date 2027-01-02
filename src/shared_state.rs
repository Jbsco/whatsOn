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

    /// Ad-hoc playlist queue. Saved beside the database on every change
    /// and restored paused at startup (#115).
    pub queue: Arc<RwLock<PlaylistQueue>>,

    /// #115: one queue save at a time, so two never share the temp file.
    pub queue_save_lock: Arc<tokio::sync::Mutex<()>>,

    /// Count of in-flight client stream sessions (active ffmpeg pipes).
    /// Used by deploy tooling to avoid restarting mid-stream.
    pub active_streams: Arc<AtomicUsize>,

    /// #186: native viewing leases (uid -> last heartbeat). A Direct Play
    /// client's byte transfer completes long before playback does (the player
    /// caches ahead), so in-flight requests cannot represent native viewers;
    /// clients renew a lease while playing instead. Folded into
    /// active_stream_count() so every "someone is watching" consumer sees them.
    pub viewing_leases: Arc<std::sync::Mutex<HashMap<String, std::time::Instant>>>,

    /// Wakes the schedule executor to drop its cache and regenerate from a
    /// fresh DB read — lets a re-index apply live without a service restart.
    pub schedule_refresh: Arc<tokio::sync::Notify>,

    /// Generated schedules keyed by channel_id -> (date_key, blocks). Written
    /// by the executor, read by API handlers (e.g. the guide) so requests
    /// never pay for a full library load + day regeneration.
    pub schedule_cache: Arc<RwLock<ScheduleCache>>,

    /// #82: the in-memory media library. `media_items` only changes when an
    /// indexer writes (startup backfill, daily incremental, manual index +
    /// refresh nudge), so request paths never scan the DB — they read this
    /// cache, loaded lazily and refreshed on the same signals that refresh
    /// schedules. None = never loaded.
    pub media_cache: Arc<RwLock<Option<Arc<Vec<MediaItem>>>>>,

    /// #82: single-flight guards. Concurrent cold paths must not multiply
    /// the expensive work — observed on a cold start: 4 simultaneous full
    /// library loads, and concurrent ~20 s generations that occupied every
    /// async worker and starved the runtime (even /health went dark).
    pub media_load_lock: Arc<tokio::sync::Mutex<()>>,
    pub generate_lock: Arc<tokio::sync::Mutex<()>>,

    /// Last weather reading (#305); None until a fetch succeeds.
    pub weather: Arc<RwLock<Option<crate::core::weather::WeatherReading>>>,

    /// #324: encoder slots that stream requests take from.
    pub transcode: Arc<crate::web::capacity::TranscodeGate>,
    /// #324: result of the last capacity self-test, if one ran.
    pub capacity_report: Arc<RwLock<Option<crate::web::capacity::CapacityReport>>>,
    /// #324: a capacity self-test is running.
    pub capacity_testing: Arc<std::sync::atomic::AtomicBool>,
    /// #121: encodes that several viewers of one channel read from.
    pub shared_encodes: Arc<crate::web::shared_encode::SharedEncodes>,
    /// #353: text subtitle tracks as small files that streams burn in from.
    pub subtitle_files: Arc<crate::web::subtitle_files::SubtitleFiles>,
    /// #120: each client's own session and queue. `queue` above is the
    /// session that everyone shares.
    pub sessions: Arc<crate::web::sessions::Sessions>,

    /// Broadcast channel for real-time updates
    pub update_tx: broadcast::Sender<StateUpdate>,
}

/// #100: on-disk schedule persistence — the cache plus a fingerprint of
/// what generated it.
#[derive(serde::Serialize, serde::Deserialize)]
struct PersistedSchedules {
    fingerprint: u64,
    cache: ScheduleCache,
}

/// #100: cheap deterministic signature of (build, channels config, library).
/// The build identity is part of it because DefaultHasher output is stable
/// across builds: without it a new binary warm-starts schedules that the
/// previous binary generated (#212).
fn schedule_fingerprint(build: &str, config: &AppConfig, media: &[MediaItem]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    build.hash(&mut h);
    // Canonicalize through Value: the channels contain HashMaps (day
    // schedules) whose direct-serialization key order randomizes per
    // process — the first live verification saw every restart as
    // 'stale'. serde_json's Value object map is key-sorted (BTreeMap),
    // making the hashed form process-stable.
    if let Ok(cfg_val) = serde_json::to_value(&config.channels) {
        cfg_val.to_string().hash(&mut h);
    }
    media.len().hash(&mut h);
    for m in media {
        m.path.hash(&mut h);
        m.duration.num_seconds().hash(&mut h);
    }
    h.finish()
}

/// #186: how long a viewing lease stays fresh without a heartbeat. Clients
/// beat every ~5s, so expiry means three-plus missed beats (gone/crashed).
pub const VIEWING_LEASE_TTL: std::time::Duration = std::time::Duration::from_secs(30);
/// #186: bound on tracked leases, against garbage or misbehaving callers.
const VIEWING_LEASE_CAP: usize = 1024;

/// #186: renew (or create) a lease at `now`, pruning expired entries first.
fn lease_renew(
    leases: &std::sync::Mutex<HashMap<String, std::time::Instant>>,
    uid: &str,
    now: std::time::Instant,
) {
    let mut map = leases.lock().unwrap();
    map.retain(|_, at| now.duration_since(*at) < VIEWING_LEASE_TTL);
    if map.len() < VIEWING_LEASE_CAP || map.contains_key(uid) {
        map.insert(uid.to_string(), now);
    }
}

/// #186: fresh leases at `now` (prunes expired entries in passing).
fn lease_count(
    leases: &std::sync::Mutex<HashMap<String, std::time::Instant>>,
    now: std::time::Instant,
) -> usize {
    let mut map = leases.lock().unwrap();
    map.retain(|_, at| now.duration_since(*at) < VIEWING_LEASE_TTL);
    map.len()
}

/// #113: whether `uid` holds a lease that is still fresh at `now`.
fn lease_fresh(
    leases: &std::sync::Mutex<HashMap<String, std::time::Instant>>,
    uid: &str,
    now: std::time::Instant,
) -> bool {
    leases
        .lock()
        .unwrap()
        .get(uid)
        .is_some_and(|at| now.duration_since(*at) < VIEWING_LEASE_TTL)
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
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct QueueItem {
    pub uid: u64,
    pub media: MediaItem,
}

/// The ad-hoc playlist under the VOD model (#73/#39): the engine owns the
/// ORDER and the current head — it NEVER consumes items on its own. The
/// only forward motion is explicit: `advance()` (the player reporting
/// `ended`, or skip) and `remove()`. Position within the head is
/// client-owned (the player seeks via fresh `?start=T` sessions);
/// `current_started` remains only as a rough anchor so a casual tune-in
/// (shell dropdown → queue channel, no `?start`) lands near-live.
#[derive(Debug, Default)]
pub struct PlaylistQueue {
    items: VecDeque<QueueItem>,
    /// Rough wall-clock anchor of the head (start()/advance() time) — an
    /// ESTIMATE for no-?start tune-ins, not a playback clock.
    current_started: Option<DateTime<Utc>>,
    /// Head-item elapsed frozen at pause; consumed by the next start()
    paused_elapsed: Option<Duration>,
    /// Only true between start() and pause()/running dry — the queue NEVER
    /// plays (or consumes items) on its own (#59: enqueueing while building
    /// a list must not start the clock; content was elapsing unseen).
    playing: bool,
    next_uid: u64,
}

/// #115: the queue as written to disk.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SavedQueue {
    version: u32,
    next_uid: u64,
    items: Vec<QueueItem>,
    /// Seconds into the head when saved. None while building.
    head_elapsed_seconds: Option<i64>,
}

const SAVED_QUEUE_VERSION: u32 = 1;

impl SavedQueue {
    /// Whether there is nothing in it to keep.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// #115: how often a playing queue saves its position. A restart resumes
/// at most this far behind where the server's estimate stood.
pub const QUEUE_SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

impl PlaylistQueue {
    /// #115: what a restart needs to bring this queue back.
    pub fn to_saved(&self, now: DateTime<Utc>) -> SavedQueue {
        let head_elapsed = if self.playing {
            self.current_started
                .map(|started| (now - started).max(Duration::zero()))
        } else {
            self.paused_elapsed
        };
        SavedQueue {
            version: SAVED_QUEUE_VERSION,
            next_uid: self.next_uid,
            items: self.items.iter().cloned().collect(),
            head_elapsed_seconds: head_elapsed.map(|d| d.num_seconds()),
        }
    }

    /// #115: a queue from its saved form, or None for a form this build does
    /// not read. It comes back paused: nothing plays until start(), which
    /// resumes the head where the save left it.
    pub fn from_saved(saved: SavedQueue) -> Option<Self> {
        if saved.version != SAVED_QUEUE_VERSION {
            return None;
        }
        let items: VecDeque<QueueItem> = saved.items.into();
        let highest_uid = items.iter().map(|i| i.uid).max().unwrap_or(0);
        let paused_elapsed = saved
            .head_elapsed_seconds
            .filter(|_| !items.is_empty())
            .map(|secs| Duration::seconds(secs.max(0)));
        Some(Self {
            items,
            current_started: None,
            paused_elapsed,
            playing: false,
            next_uid: saved.next_uid.max(highest_uid),
        })
    }

    /// Append media to the queue. Never starts playback — the queue is in
    /// its building state until start() is called explicitly.
    pub fn enqueue(&mut self, media: MediaItem) -> u64 {
        self.next_uid += 1;
        let uid = self.next_uid;
        self.items.push_back(QueueItem { uid, media });
        uid
    }

    /// #73/#39: the ONLY way the queue moves forward. Pops the head iff its
    /// uid matches `expected_uid` — the player names which item ended, so a
    /// racing double-`ended` (two clients, or a reload crossing the event)
    /// is idempotent: the second call names an already-gone uid and no-ops.
    /// The next item anchors at `now`; running dry returns to building.
    pub fn advance(&mut self, expected_uid: u64, now: DateTime<Utc>) -> bool {
        if !self.playing {
            return false;
        }
        if self.items.front().is_none_or(|h| h.uid != expected_uid) {
            return false;
        }
        self.items.pop_front();
        self.paused_elapsed = None;
        if self.items.is_empty() {
            self.current_started = None;
            self.playing = false;
        } else {
            self.current_started = Some(now);
        }
        true
    }

    /// Begin (or resume) playback: anchors the wall clock at `now`, resuming
    /// a paused head from its frozen offset — item 1 plays from 0:00 when
    /// starting fresh, never from however long the list took to build.
    pub fn start(&mut self, now: DateTime<Utc>) -> bool {
        if self.items.is_empty() {
            self.playing = false;
            return false;
        }
        if self.playing {
            return true;
        }
        let resume = self.paused_elapsed.take().unwrap_or_else(Duration::zero);
        self.current_started = Some(now - resume);
        self.playing = true;
        true
    }

    /// Freeze playback, retaining the head's position for the next start().
    pub fn pause(&mut self, now: DateTime<Utc>) {
        if self.playing {
            if let Some(started) = self.current_started {
                self.paused_elapsed = Some((now - started).max(Duration::zero()));
            }
        }
        self.playing = false;
        self.current_started = None;
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// #120: the first item is now `offset` in, as its driver's player
    /// reports. A playing queue moves its anchor; a paused one keeps the
    /// offset for the next start(). An empty queue has nothing to move.
    pub fn seek(&mut self, offset: Duration, now: DateTime<Utc>) {
        let Some(head) = self.items.front() else {
            return;
        };
        let offset = offset.clamp(Duration::zero(), head.media.duration.max(Duration::zero()));
        if self.playing {
            self.current_started = Some(now - offset);
        } else {
            self.paused_elapsed = Some(offset);
        }
    }

    /// Remove an item by uid. Removing the currently-playing item skips to
    /// the next one (which starts now). Returns false if the uid is unknown.
    pub fn remove(&mut self, uid: u64, now: DateTime<Utc>) -> bool {
        let Some(pos) = self.items.iter().position(|i| i.uid == uid) else {
            return false;
        };
        self.items.remove(pos);
        if pos == 0 {
            // The head's frozen offset belongs to the removed item
            self.paused_elapsed = None;
            self.current_started = if self.playing && !self.items.is_empty() {
                Some(now)
            } else {
                None
            };
            if self.items.is_empty() {
                self.playing = false;
            }
        }
        true
    }

    /// Reorder the pending items (everything after the now-playing head) to
    /// match `order` (a list of uids). The head is never moved — it's on
    /// screen. Uids not present are ignored; pending items omitted from
    /// `order` keep their relative order and are appended after the listed
    /// ones. Sending the full desired order makes this idempotent and
    /// robust against races with concurrent add/remove.
    pub fn set_pending_order(&mut self, order: &[u64]) {
        if self.items.len() <= 1 {
            return;
        }
        // While playing, the head is on screen and never moves; while
        // building/paused every item — including position 0 — is reorderable.
        let head = if self.playing {
            self.items.pop_front()
        } else {
            None
        };
        let mut remaining: Vec<QueueItem> = self.items.drain(..).collect();

        let mut reordered: VecDeque<QueueItem> = VecDeque::with_capacity(remaining.len() + 1);
        if let Some(h) = head {
            reordered.push_back(h);
        }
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
    /// through the exact same streaming path as configured channels. The
    /// block's start_time is the rough anchor — no-?start tune-ins derive
    /// an approximate offset from it; the queue page always sends ?start.
    pub fn current_block(&self) -> Option<ScheduleBlock> {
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
    pub fn snapshot(&self) -> Vec<QueueItem> {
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
        let subtitle_files = Arc::new(crate::web::subtitle_files::SubtitleFiles::new(
            config
                .app
                .resolved_database_path()
                .parent()
                .map(|p| p.join("subtitles")),
        ));

        Self {
            config,
            db,
            config_path: None,
            playback_states: Arc::new(RwLock::new(HashMap::new())),
            queue: Arc::new(RwLock::new(PlaylistQueue::default())),
            queue_save_lock: Arc::new(tokio::sync::Mutex::new(())),
            active_streams: Arc::new(AtomicUsize::new(0)),
            viewing_leases: Arc::new(std::sync::Mutex::new(HashMap::new())),
            schedule_refresh: Arc::new(tokio::sync::Notify::new()),
            schedule_cache: Arc::new(RwLock::new(HashMap::new())),
            media_cache: Arc::new(RwLock::new(None)),
            media_load_lock: Arc::new(tokio::sync::Mutex::new(())),
            generate_lock: Arc::new(tokio::sync::Mutex::new(())),
            weather: Arc::new(RwLock::new(None)),
            transcode: Arc::new(crate::web::capacity::TranscodeGate::new(
                crate::web::capacity::DEFAULT_SLOTS,
            )),
            capacity_report: Arc::new(RwLock::new(None)),
            capacity_testing: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            shared_encodes: Arc::new(crate::web::shared_encode::SharedEncodes::default()),
            subtitle_files,
            sessions: Arc::new(crate::web::sessions::Sessions::default()),
            update_tx,
        }
    }

    /// Number of clients that count as watching: in-flight stream transfers
    /// plus fresh viewing leases (#186 — Direct Play transfers finish ahead
    /// of playback, and #113 — web queue refills idle between bursts, so
    /// transfers alone undercount both).
    pub fn active_stream_count(&self) -> usize {
        self.active_streams.load(Ordering::SeqCst)
            + lease_count(&self.viewing_leases, std::time::Instant::now())
    }

    /// #186: renew a viewing lease (heartbeat).
    pub fn renew_viewing_lease(&self, uid: &str) {
        lease_renew(&self.viewing_leases, uid, std::time::Instant::now());
    }

    /// #113: whether `uid` holds a fresh viewing lease right now.
    pub fn has_viewing_lease(&self, uid: &str) -> bool {
        lease_fresh(&self.viewing_leases, uid, std::time::Instant::now())
    }

    /// #186: end a lease immediately (clean stop/suspend), so a parked client
    /// reads idle without waiting out the TTL.
    pub fn end_viewing_lease(&self, uid: &str) {
        self.viewing_leases.lock().unwrap().remove(uid);
    }

    /// Ask the executor to regenerate schedules from a fresh DB read (e.g.
    /// after a re-index). Buffered: a request made while the executor is busy
    /// is honored on its next wait.
    pub fn request_schedule_refresh(&self) {
        self.schedule_refresh.notify_one();
    }

    /// #82: the media library snapshot for request/generation paths. Loads
    /// from the DB once, then serves the cached Arc (clone-cheap). Per-
    /// request full scans on a 33k-item library starved the connection pool
    /// and left the guide bar-less until the stampede cleared.
    pub async fn media(&self) -> crate::Result<Arc<Vec<MediaItem>>> {
        if let Some(cached) = self.media_cache.read().await.as_ref() {
            return Ok(cached.clone());
        }
        // Single-flight the initial load: N concurrent misses ran N full
        // scans (4 observed at one instant on the 33k library).
        let _g = self.media_load_lock.lock().await;
        if let Some(cached) = self.media_cache.read().await.as_ref() {
            return Ok(cached.clone());
        }
        self.refresh_media_cache().await
    }

    /// #82: reload the media cache from the DB — called when an index run
    /// completes (startup backfill, the indexer's refresh nudge), the only
    /// points where `media_items` changes.
    pub async fn refresh_media_cache(&self) -> crate::Result<Arc<Vec<MediaItem>>> {
        let items = Arc::new(self.db.get_all_media().await?);
        *self.media_cache.write().await = Some(items.clone());
        Ok(items)
    }

    /// #100: where generated schedules persist across restarts — a sibling
    /// of the database file (the state dir deploys never touch).
    fn schedule_cache_file(&self) -> Option<std::path::PathBuf> {
        self.config
            .app
            .resolved_database_path()
            .parent()
            .map(|p| p.join("schedule_cache.json"))
    }

    /// #100: write the current schedule cache + fingerprint to disk
    /// (temp + rename). Failures warn and never affect serving.
    pub async fn persist_schedule_cache(&self) {
        let Some(path) = self.schedule_cache_file() else {
            return;
        };
        let Ok(media) = self.media().await else {
            return;
        };
        let snapshot = self.schedule_cache.read().await.clone();
        let doc = PersistedSchedules {
            fingerprint: schedule_fingerprint(crate::BUILD_VERSION, &self.config, &media),
            cache: snapshot,
        };
        let Ok(json) = serde_json::to_vec(&doc) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if let Err(e) = tokio::fs::write(&tmp, &json).await {
            tracing::warn!("schedule persist failed: {}", e);
            return;
        }
        if let Err(e) = tokio::fs::rename(&tmp, &path).await {
            tracing::warn!("schedule persist rename failed: {}", e);
        }
    }

    /// #100: restore persisted schedules at startup when the fingerprint
    /// (build identity + channels config + library signature) still matches,
    /// so a restart of the same build serves the guide instantly instead of
    /// opening a bar-less regeneration window. Mismatch or damage = start
    /// cold; a new build always starts cold once (#212).
    pub async fn load_persisted_schedule_cache(&self) {
        let Some(path) = self.schedule_cache_file() else {
            return;
        };
        let Ok(bytes) = tokio::fs::read(&path).await else {
            return;
        };
        let Ok(doc) = serde_json::from_slice::<PersistedSchedules>(&bytes) else {
            tracing::warn!("persisted schedules unreadable — regenerating");
            return;
        };
        let Ok(media) = self.media().await else {
            return;
        };
        if doc.fingerprint != schedule_fingerprint(crate::BUILD_VERSION, &self.config, &media) {
            tracing::info!(
                "persisted schedules stale (build, config or library changed) — regenerating"
            );
            return;
        }
        let channels = doc.cache.len();
        let blocks: usize = doc.cache.values().map(|(_, b)| b.len()).sum();
        *self.schedule_cache.write().await = doc.cache;
        tracing::info!(
            "restored persisted schedules: {} channels, {} blocks (warm start)",
            channels,
            blocks
        );
    }

    /// #115: where the queue is saved: beside the database, as the schedule
    /// cache is.
    fn queue_file(&self) -> Option<std::path::PathBuf> {
        self.config
            .app
            .resolved_database_path()
            .parent()
            .map(|p| p.join("queue.json"))
    }

    /// #115: write the queue to disk (temp + rename). Called after every
    /// change to it. Failures warn and never affect serving.
    pub async fn persist_queue(&self) {
        let Some(path) = self.queue_file() else {
            return;
        };
        let _one_at_a_time = self.queue_save_lock.lock().await;
        let saved = self.queue.read().await.to_saved(Utc::now());
        let Ok(json) = serde_json::to_vec(&saved) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if let Err(e) = tokio::fs::write(&tmp, &json).await {
            tracing::warn!("queue save failed: {}", e);
            return;
        }
        if let Err(e) = tokio::fs::rename(&tmp, &path).await {
            tracing::warn!("queue save rename failed: {}", e);
        }
    }

    /// #115: bring the saved queue back at startup, paused. A missing file
    /// is a first start; a file this build cannot read leaves the queue
    /// empty.
    pub async fn load_persisted_queue(&self) {
        let Some(path) = self.queue_file() else {
            return;
        };
        let Ok(bytes) = tokio::fs::read(&path).await else {
            return;
        };
        let restored = serde_json::from_slice::<SavedQueue>(&bytes)
            .ok()
            .and_then(PlaylistQueue::from_saved);
        let Some(queue) = restored else {
            tracing::warn!("saved queue unreadable: starting with an empty queue");
            return;
        };
        let count = queue.items.len();
        if count == 0 {
            return;
        }
        *self.queue.write().await = queue;
        tracing::info!("restored the queue: {} item(s), paused", count);
    }

    /// #115: while the queue plays, save its position every
    /// QUEUE_SAVE_EVERY, so a restart resumes close to it.
    pub fn spawn_queue_saver(&self) {
        let state = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(QUEUE_SAVE_EVERY);
            loop {
                tick.tick().await;
                if state.queue.read().await.is_playing() {
                    state.persist_queue().await;
                }
            }
        });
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

    #[tokio::test]
    async fn test_schedule_persistence_round_trip_and_fingerprint() {
        // #100: persist -> restore round-trips when nothing changed;
        // a config change invalidates via the fingerprint.
        let dir =
            std::env::temp_dir().join(format!("whatson-sched-persist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mk_cfg = |name: &str| {
            let mut c = AppConfig {
                app: Default::default(),
                channels: vec![crate::core::channel::Channel::new(
                    crate::core::types::ChannelId(name.to_string()),
                    name.to_string(),
                    crate::core::channel::ScheduleTemplate::Marathon {
                        block_duration: None,
                        order: crate::core::channel::MarathonOrder::Listed,
                    },
                )],
                media_paths: Vec::new(),
            };
            c.app.database_path = dir.join("whatson.db");
            c
        };
        let db = MediaDatabase::new_in_memory().await.unwrap();
        let state = SharedAppState::new(mk_cfg("some-channel"), db.clone());

        let block = crate::schedule_engine::generator::ScheduleBlock {
            id: BlockId::generate(),
            channel_id: ChannelId::new("some-channel"),
            start_time: Utc::now(),
            end_time: Utc::now() + Duration::seconds(600),
            primary_media: MediaItem::new(
                crate::core::types::MediaId::new("x"),
                std::path::PathBuf::from("/lib/x.mp4"),
                Duration::seconds(600),
                crate::core::types::MediaType::Video,
            ),
            fill_media: Vec::new(),
        };
        state
            .schedule_cache
            .write()
            .await
            .insert("some-channel".into(), ("2026-01-01".into(), vec![block]));
        state.persist_schedule_cache().await;

        // Same config + db: restores
        let fresh = SharedAppState::new(mk_cfg("some-channel"), db.clone());
        fresh.load_persisted_schedule_cache().await;
        assert_eq!(fresh.schedule_cache.read().await.len(), 1, "restored");

        // Different channels config: fingerprint mismatch, stays cold
        let other = SharedAppState::new(mk_cfg("other-channel"), db);
        other.load_persisted_schedule_cache().await;
        assert!(
            other.schedule_cache.read().await.is_empty(),
            "stale discarded"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_schedule_fingerprint_changes_with_the_build() {
        // #212: a deploy with unchanged config and library must not
        // warm-start schedules generated by the previous binary.
        let cfg = AppConfig {
            app: Default::default(),
            channels: Vec::new(),
            media_paths: Vec::new(),
        };
        let media = vec![MediaItem::new(
            crate::core::types::MediaId::new("x"),
            std::path::PathBuf::from("/lib/x.mp4"),
            Duration::seconds(600),
            crate::core::types::MediaType::Video,
        )];
        let a = schedule_fingerprint("v1.0.0", &cfg, &media);
        assert_eq!(a, schedule_fingerprint("v1.0.0", &cfg, &media));
        assert_ne!(a, schedule_fingerprint("v1.0.1", &cfg, &media));
        assert_ne!(a, schedule_fingerprint("v1.0.0-1-gabcdef0", &cfg, &media));
    }

    #[tokio::test]
    async fn test_media_cache_lazy_load_then_explicit_refresh() {
        let db = MediaDatabase::new_in_memory().await.unwrap();
        let cfg = AppConfig {
            app: Default::default(),
            channels: Vec::new(),
            media_paths: Vec::new(),
        };
        let state = SharedAppState::new(cfg, db);

        let mk = |n: &str| {
            MediaItem::new(
                crate::core::types::MediaId::new(n),
                std::path::PathBuf::from(format!("/lib/{n}.mp4")),
                Duration::seconds(60),
                crate::core::types::MediaType::Episode,
            )
        };
        state.db.upsert_media(&mk("a")).await.unwrap();
        state.db.upsert_media(&mk("b")).await.unwrap();

        assert_eq!(state.media().await.unwrap().len(), 2);
        // New rows must NOT appear until an explicit refresh — request
        // paths never rescan on their own.
        state.db.upsert_media(&mk("c")).await.unwrap();
        assert_eq!(state.media().await.unwrap().len(), 2);
        state.refresh_media_cache().await.unwrap();
        assert_eq!(state.media().await.unwrap().len(), 3);
    }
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
    fn test_viewing_leases_renew_expire_end() {
        // #186: leases count while fresh, expire past the TTL, and an
        // explicit end drops them immediately. Synthetic clock, no sleeps.
        let map = std::sync::Mutex::new(HashMap::new());
        let t0 = std::time::Instant::now();
        lease_renew(&map, "a", t0);
        lease_renew(&map, "b", t0);
        assert_eq!(lease_count(&map, t0), 2);

        // a heartbeats mid-TTL; b never does. Past b's TTL only a is fresh.
        lease_renew(&map, "a", t0 + VIEWING_LEASE_TTL / 2);
        let later = t0 + VIEWING_LEASE_TTL + std::time::Duration::from_secs(1);
        assert_eq!(lease_count(&map, later), 1);

        // Clean stop: the lease disappears without waiting out the TTL.
        map.lock().unwrap().remove("a");
        assert_eq!(lease_count(&map, later), 0);
    }

    #[test]
    fn test_lease_fresh_tracks_one_uid() {
        // #113: a queue stream skips its guard only while its own uid
        // holds a fresh lease.
        let map = std::sync::Mutex::new(HashMap::new());
        let t0 = std::time::Instant::now();
        assert!(!lease_fresh(&map, "a", t0));
        lease_renew(&map, "a", t0);
        assert!(lease_fresh(&map, "a", t0));
        assert!(!lease_fresh(&map, "b", t0));
        let later = t0 + VIEWING_LEASE_TTL + std::time::Duration::from_secs(1);
        assert!(!lease_fresh(&map, "a", later));
    }

    #[test]
    fn test_queue_never_advances_on_time_only_on_events() {
        // #73/#39: the wall clock NEVER consumes items — hours can pass and
        // the head stays the head. Only advance() moves the queue.
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        let a = q.enqueue(item("a", 100));
        let b = q.enqueue(item("b", 200));
        q.start(t0);

        // Far beyond both items' durations: still a, both items present
        assert_eq!(q.current_block().unwrap().primary_media.id.0, "a");
        assert_eq!(q.snapshot().len(), 2);

        // The player reports a ended: b anchors at the advance time
        let t1 = t0 + Duration::seconds(5000);
        assert!(q.advance(a, t1));
        let block = q.current_block().unwrap();
        assert_eq!(block.primary_media.id.0, "b");
        assert_eq!(block.start_time, t1);

        // b ends: queue drains back to building
        assert!(q.advance(b, t1 + Duration::seconds(1)));
        assert!(q.current_block().is_none());
        assert!(q.snapshot().is_empty());
        assert!(!q.is_playing());
    }

    #[test]
    fn test_advance_requires_matching_head_uid() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        let a = q.enqueue(item("a", 100));
        let b = q.enqueue(item("b", 100));
        q.start(t0);

        // Wrong uid (a pending item): no-op
        assert!(!q.advance(b, t0));
        assert_eq!(q.current_block().unwrap().primary_media.id.0, "a");

        // Correct uid advances; the RACING second report of the same uid
        // (double `ended` from two clients) must no-op
        assert!(q.advance(a, t0));
        assert!(!q.advance(a, t0));
        assert_eq!(q.current_block().unwrap().primary_media.id.0, "b");

        // A building/paused queue never advances
        q.pause(t0);
        assert!(!q.advance(b, t0));
    }

    #[test]
    fn test_queue_remove_head_skips() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        let a = q.enqueue(item("a", 100));
        q.enqueue(item("b", 200));
        q.start(t0);

        // Remove the playing item: b starts immediately
        let t1 = t0 + Duration::seconds(10);
        assert!(q.remove(a, t1));
        let block = q.current_block().unwrap();
        assert_eq!(block.primary_media.id.0, "b");
        assert_eq!(block.start_time, t1);
    }

    #[test]
    fn test_queue_remove_pending_leaves_current_untouched() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        q.enqueue(item("a", 100));
        let b = q.enqueue(item("b", 200));
        q.start(t0);
        let t1 = t0 + Duration::seconds(10);
        assert!(q.remove(b, t1));
        let block = q.current_block().unwrap();
        assert_eq!(block.primary_media.id.0, "a");
        assert_eq!(block.start_time, t0);
        assert!(!q.remove(999, t1), "unknown uid should return false");
    }

    #[test]
    fn test_reorder_pending_preserves_head() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        q.enqueue(item("a", 100)); // head, uid 1
        let b = q.enqueue(item("b", 100)); // uid 2
        let c = q.enqueue(item("c", 100)); // uid 3
        let d = q.enqueue(item("d", 100)); // uid 4
        q.start(t0);

        // Reverse the pending order: [d, c, b]
        q.set_pending_order(&[d, c, b]);
        let snap = q.snapshot();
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
        q.enqueue(item("a", 100)); // head
        let b = q.enqueue(item("b", 100));
        let c = q.enqueue(item("c", 100));
        q.enqueue(item("d", 100)); // uid 4, omitted from order
        q.start(t0);

        // Only name c then b (plus a bogus uid); d must land after them
        q.set_pending_order(&[c, 999, b]);
        let ids: Vec<_> = q.snapshot().iter().map(|i| i.media.id.0.clone()).collect();
        assert_eq!(ids, vec!["a", "c", "b", "d"]);
    }

    #[test]
    fn test_enqueue_to_idle_queue_stays_building_until_started() {
        // #59 semantics under the VOD engine: draining (via advance) returns
        // to building; later enqueues stay building until an explicit start,
        // which anchors at press time.
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        let a = q.enqueue(item("a", 30));
        q.start(t0);
        assert!(q.advance(a, t0 + Duration::seconds(30)));
        // drained → building; a later enqueue must not play on its own
        let t1 = t0 + Duration::seconds(500);
        q.enqueue(item("b", 30));
        assert!(q.current_block().is_none());
        // explicit start anchors b at press time
        let press = t1 + Duration::seconds(10);
        q.start(press);
        let block = q.current_block().unwrap();
        assert_eq!(block.primary_media.id.0, "b");
        assert_eq!(block.start_time, press);
    }

    #[tokio::test]
    async fn test_shared_state_creation() {
        // Would need mock config and db for full test
        // This is a placeholder
    }

    #[test]
    fn building_queue_never_consumes_or_plays() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        q.enqueue(item("a", 100));
        // Hours later, still building: nothing played, nothing consumed
        let _hours_later_would_be = t0 + Duration::seconds(10_000);
        assert!(!q.is_playing());
        assert!(q.current_block().is_none());
        assert_eq!(q.snapshot().len(), 1);
    }

    #[test]
    fn start_anchors_at_press_not_at_enqueue() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        q.enqueue(item("a", 100));
        let press = t0 + Duration::seconds(300);
        assert!(q.start(press));
        let block = q.current_block().unwrap();
        assert_eq!(block.primary_media.id.0, "a");
        assert_eq!(block.start_time, press, "item 1 plays from 0:00 at press");
    }

    #[test]
    fn pause_freezes_offset_and_resume_continues() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        q.enqueue(item("a", 100));
        q.start(t0);
        q.pause(t0 + Duration::seconds(30));
        assert!(!q.is_playing());
        assert!(q.current_block().is_none());
        // Resume much later: head continues from 0:30
        let t1 = t0 + Duration::seconds(900);
        q.start(t1);
        let block = q.current_block().unwrap();
        assert_eq!(block.start_time, t1 - Duration::seconds(30));
    }

    #[test]
    fn remove_head_while_paused_clears_frozen_offset() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        let a = q.enqueue(item("a", 100));
        q.enqueue(item("b", 100));
        q.start(t0);
        q.pause(t0 + Duration::seconds(30));
        assert!(q.remove(a, t0 + Duration::seconds(40)));
        let t1 = t0 + Duration::seconds(60);
        q.start(t1);
        let block = q.current_block().unwrap();
        assert_eq!(block.primary_media.id.0, "b");
        assert_eq!(block.start_time, t1, "next head starts from 0:00");
    }

    #[test]
    fn reorder_while_building_can_move_position_zero() {
        let mut q = PlaylistQueue::default();
        let a = q.enqueue(item("a", 100));
        let b = q.enqueue(item("b", 100));
        let c = q.enqueue(item("c", 100));
        q.set_pending_order(&[c, a, b]);
        let snap = q.snapshot();
        let ids: Vec<&str> = snap.iter().map(|i| i.media.id.0.as_str()).collect();
        assert_eq!(ids, vec!["c", "a", "b"], "no pinned head while building");
    }

    #[test]
    fn saved_queue_comes_back_paused_at_its_position() {
        // #115: playing for 40 s, then saved and restored.
        let t0 = Utc::now();
        let mut q = PlaylistQueue::default();
        let a = q.enqueue(item("a", 600));
        let b = q.enqueue(item("b", 300));
        q.start(t0);
        let saved = q.to_saved(t0 + Duration::seconds(40));

        let json = serde_json::to_vec(&saved).unwrap();
        let mut back = PlaylistQueue::from_saved(serde_json::from_slice(&json).unwrap()).unwrap();
        assert!(!back.is_playing());
        assert!(back.current_block().is_none());
        let uids: Vec<u64> = back.snapshot().iter().map(|i| i.uid).collect();
        assert_eq!(uids, vec![a, b]);

        // start() resumes the head 40 s in, whenever it is pressed.
        let later = t0 + Duration::hours(3);
        assert!(back.start(later));
        assert_eq!(back.started_at(), Some(later - Duration::seconds(40)));
        // New items never reuse a uid from before the restart.
        assert!(back.enqueue(item("c", 60)) > b);
    }

    #[test]
    fn saved_queue_keeps_building_and_paused_states() {
        let t0 = Utc::now();
        let mut q = PlaylistQueue::default();
        q.enqueue(item("a", 600));
        // Building: no position to resume from.
        let mut back = PlaylistQueue::from_saved(q.to_saved(t0)).unwrap();
        assert!(back.start(t0));
        assert_eq!(back.started_at(), Some(t0));

        // Paused 25 s in: saved later, it still resumes at 25 s.
        q.start(t0);
        q.pause(t0 + Duration::seconds(25));
        let mut back = PlaylistQueue::from_saved(q.to_saved(t0 + Duration::hours(1))).unwrap();
        let later = t0 + Duration::hours(2);
        assert!(back.start(later));
        assert_eq!(back.started_at(), Some(later - Duration::seconds(25)));
    }

    #[test]
    fn saved_queue_of_another_version_is_refused() {
        let mut q = PlaylistQueue::default();
        q.enqueue(item("a", 600));
        let mut saved = q.to_saved(Utc::now());
        saved.version += 1;
        assert!(PlaylistQueue::from_saved(saved).is_none());
    }

    #[tokio::test]
    async fn test_queue_persistence_round_trip() {
        // #115: a second state on that same database directory, as a
        // restarted server has, sees the queue that the first one saved.
        let dir =
            std::env::temp_dir().join(format!("whatson-queue-persist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = AppConfig {
            app: Default::default(),
            channels: Vec::new(),
            media_paths: Vec::new(),
        };
        config.app.database_path = dir.join("whatson.db");
        let db = MediaDatabase::new_in_memory().await.unwrap();
        let state = SharedAppState::new(config.clone(), db.clone());
        let uid = state.queue.write().await.enqueue(item("a", 600));
        state.queue.write().await.start(Utc::now());
        state.persist_queue().await;

        let restarted = SharedAppState::new(config.clone(), db.clone());
        restarted.load_persisted_queue().await;
        {
            let q = restarted.queue.read().await;
            assert!(!q.is_playing());
            assert_eq!(q.snapshot().first().map(|i| i.uid), Some(uid));
        }

        // An emptied queue is saved too: nothing comes back after it.
        state.queue.write().await.remove(uid, Utc::now());
        state.persist_queue().await;
        let emptied = SharedAppState::new(config.clone(), db.clone());
        emptied.load_persisted_queue().await;
        assert!(emptied.queue.read().await.snapshot().is_empty());

        // A damaged file leaves the queue empty instead of stopping startup.
        std::fs::write(dir.join("queue.json"), b"{ not json").unwrap();
        let damaged = SharedAppState::new(config, db);
        damaged.load_persisted_queue().await;
        assert!(damaged.queue.read().await.snapshot().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seek_moves_the_anchor_of_a_playing_queue_and_the_offset_of_a_paused_one() {
        // #120
        let t0 = Utc::now();
        let mut q = PlaylistQueue::default();
        q.seek(Duration::seconds(30), t0); // empty: nothing happens
        q.enqueue(item("a", 600));
        q.start(t0);
        let later = t0 + Duration::seconds(10);
        q.seek(Duration::seconds(300), later);
        assert_eq!(q.started_at(), Some(later - Duration::seconds(300)));
        // Past the end is the end.
        q.seek(Duration::seconds(9000), later);
        assert_eq!(q.started_at(), Some(later - Duration::seconds(600)));

        q.pause(later);
        q.seek(Duration::seconds(45), later);
        let resumed = later + Duration::hours(1);
        assert!(q.start(resumed));
        assert_eq!(q.started_at(), Some(resumed - Duration::seconds(45)));
    }

    #[test]
    fn queue_runs_dry_back_to_building_state() {
        let mut q = PlaylistQueue::default();
        let t0 = Utc::now();
        let a = q.enqueue(item("a", 10));
        q.start(t0);
        // #73: draining happens via the player's ended report, never time
        assert!(q.advance(a, t0 + Duration::seconds(11)));
        assert!(!q.is_playing(), "drained queue returns to building");
        q.enqueue(item("b", 10));
        assert!(
            q.current_block().is_none(),
            "new items after drain do not auto-play"
        );
    }
}
