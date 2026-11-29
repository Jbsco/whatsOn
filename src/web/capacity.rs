/*******************************************************************************
 *  Transcode capacity - how many encodes this machine carries (#324)
 *
 *  A server is told how many transcoded streams it should carry at once. Its
 *  self-test runs one fixed clip through the real encoders, several at a
 *  time, and sizes the hardware and software slots from what it measures.
 ******************************************************************************/

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tracing::{info, warn};

use crate::web::AppState;

/// Render node that hardware encodes go through.
pub const VAAPI_DEVICE: &str = "/dev/dri/renderD128";

/// Slots when no number of streams is asked for: what the code had fixed
/// before this setting existed.
pub const DEFAULT_SLOTS: Slots = Slots {
    hardware: 2,
    software: 3,
    total: 5,
};

/// Most streams a setting may ask for and a self-test will try.
pub const MOST_STREAMS: u32 = 12;

/// Hardware encodes a self-test tries at once unless the configuration says
/// otherwise. Some GPU drivers fail or crash past their session limit, so
/// the test stays at what the code allowed before it existed.
pub const HARDWARE_MOST: u32 = 2;

/// A level passes when its slowest encode runs this many times realtime.
/// Channel streams are paced at 1.1, and a server has other work as well.
pub const NEEDED_SPEED: f64 = 1.3;

/// Length of the test clip in seconds.
const CLIP_SECONDS: f64 = 8.0;

/// How many transcodes may run at once: on each encoder, and altogether.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slots {
    /// On the hardware encoder.
    pub hardware: usize,
    /// On the CPU. Streams with burned-in subtitles always go there.
    pub software: usize,
    /// On both together.
    pub total: usize,
}

/// One transcode's place: a slot on its encoder and one of the total. Both
/// go back when this is dropped.
pub struct SlotPermit {
    _total: OwnedSemaphorePermit,
    _encoder: OwnedSemaphorePermit,
}

struct Sized {
    slots: Slots,
    total: Arc<Semaphore>,
    hardware: Arc<Semaphore>,
    software: Arc<Semaphore>,
}

impl Sized {
    fn new(slots: Slots) -> Self {
        Self {
            slots,
            total: Arc::new(Semaphore::new(slots.total)),
            hardware: Arc::new(Semaphore::new(slots.hardware)),
            software: Arc::new(Semaphore::new(slots.software)),
        }
    }
}

/// Where stream requests take their encoder slot from.
pub struct TranscodeGate {
    inner: std::sync::RwLock<Sized>,
}

impl TranscodeGate {
    pub fn new(slots: Slots) -> Self {
        Self {
            inner: std::sync::RwLock::new(Sized::new(slots)),
        }
    }

    pub fn slots(&self) -> Slots {
        self.inner.read().unwrap().slots
    }

    /// New sizes for requests from now on. An encode that is running keeps
    /// the slot it took and gives it back to the old count.
    pub fn resize(&self, slots: Slots) {
        *self.inner.write().unwrap() = Sized::new(slots);
    }

    /// A hardware slot, or None when the hardware encoder or the total is
    /// full.
    pub fn try_hardware(&self) -> Option<SlotPermit> {
        let (total, encoder) = {
            let sized = self.inner.read().unwrap();
            (sized.total.clone(), sized.hardware.clone())
        };
        Self::take(total, encoder)
    }

    /// A software slot, or None when the CPU's slots or the total are full.
    pub fn try_software(&self) -> Option<SlotPermit> {
        let (total, encoder) = {
            let sized = self.inner.read().unwrap();
            (sized.total.clone(), sized.software.clone())
        };
        Self::take(total, encoder)
    }

    fn take(total: Arc<Semaphore>, encoder: Arc<Semaphore>) -> Option<SlotPermit> {
        let _total = total.try_acquire_owned().ok()?;
        let _encoder = encoder.try_acquire_owned().ok()?;
        Some(SlotPermit { _total, _encoder })
    }
}

/// What happened when some encodes ran at once.
#[derive(Debug, Clone, PartialEq)]
pub enum Level {
    /// All finished, the slowest at this many times realtime.
    Passed { slowest: f64 },
    /// All finished, and the slowest was under NEEDED_SPEED.
    TooSlow { slowest: f64 },
    /// One did not finish.
    Failed { reason: String },
}

/// What a search over levels found.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub slots: Slots,
    /// Why the hardware encoder took no more, when it stopped short.
    pub hardware_limit: Option<String>,
    /// Why the CPU took no more, when it stopped short.
    pub software_limit: Option<String>,
}

/// Runs levels one more at a time and answers with the last count that
/// passed, and why the next one did not.
async fn climb<F, Fut>(most: u32, what: &str, mut level: F) -> (u32, Option<String>)
where
    F: FnMut(u32) -> Fut,
    Fut: Future<Output = Level>,
{
    let mut passed = 0;
    for count in 1..=most {
        match level(count).await {
            Level::Passed { .. } => passed = count,
            Level::TooSlow { slowest } => {
                return (
                    passed,
                    Some(format!(
                        "{count} {what} at once ran at {slowest:.1} times realtime"
                    )),
                )
            }
            Level::Failed { reason } => {
                return (
                    passed,
                    Some(format!("{what} number {count} failed: {reason}")),
                )
            }
        }
    }
    (passed, None)
}

/// Finds how many encodes a machine carries. `run(hardware, software)` runs
/// that many encodes of each kind at once and says how it went.
///
/// Three climbs, each one more at a time:
/// 1. Hardware encodes alone, up to `wanted` and never past `hardware_most`
///    (0 there means no hardware encoder).
/// 2. Software encodes alone, up to `wanted`. Any stream may need the CPU:
///    subtitles are drawn there, and so is whatever the hardware has no
///    room for.
/// 3. Software encodes beside the hardware ones from step 1, until both
///    together reach `wanted`.
///
/// The total is what step 3 saw running together. Any mix inside the three
/// counts asks no more of the machine than a level that passed, as long as
/// a hardware encode costs the CPU less than a software one.
pub async fn find_capacity<F, Fut>(wanted: u32, hardware_most: u32, mut run: F) -> Found
where
    F: FnMut(u32, u32) -> Fut,
    Fut: Future<Output = Level>,
{
    let (hardware, mut hardware_limit) = if hardware_most > 0 {
        climb(wanted.min(hardware_most), "hardware encodes", |count| {
            run(count, 0)
        })
        .await
    } else {
        (0, Some("no hardware encoder was found".to_string()))
    };
    if hardware_limit.is_none() && hardware_most < wanted {
        hardware_limit = Some(format!(
            "hardware encodes were tried up to {hardware_most}, the most that the configuration allows"
        ));
    }

    let (software, software_limit) = climb(wanted, "software encodes", |count| run(0, count)).await;

    let beside = wanted.saturating_sub(hardware).min(software);
    let (mixed, mixed_limit) = if hardware > 0 && beside > 0 {
        climb(
            beside,
            &format!("software encodes beside {hardware} hardware ones"),
            |count| run(hardware, count),
        )
        .await
    } else {
        (beside, None)
    };

    Found {
        slots: Slots {
            hardware: hardware as usize,
            software: software as usize,
            total: (hardware + mixed) as usize,
        },
        hardware_limit,
        software_limit: software_limit.or(mixed_limit),
    }
}

/// Result of one self-test, as kept beside the database and shown to an
/// operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapacityReport {
    /// Streams that were asked for.
    pub wanted: u32,
    /// Most hardware encodes that the test was allowed to try at once.
    #[serde(default)]
    pub hardware_most: u32,
    /// Slots that the test saw running together at NEEDED_SPEED or better.
    pub slots: Slots,
    /// Whether those slots reach `wanted`.
    pub enough: bool,
    /// One or two sentences for a person.
    pub summary: String,
    /// The ffmpeg that was measured. Another version means another test.
    pub ffmpeg: String,
    /// When it ran (RFC 3339).
    pub tested_at: String,
}

impl CapacityReport {
    fn from_found(
        wanted: u32,
        hardware_most: u32,
        found: &Found,
        ffmpeg: String,
        tested_at: String,
    ) -> Self {
        let slots = found.slots;
        let enough = slots.total as u32 >= wanted;
        let mut summary = format!(
            "This machine runs {} of {} wanted streams at once. Its hardware encoder takes {} of them, and its CPU can encode {}, which is also the most streams with burned-in subtitles.",
            (slots.total as u32).min(wanted),
            wanted,
            slots.hardware,
            slots.software
        );
        if !enough {
            for limit in [&found.hardware_limit, &found.software_limit]
                .into_iter()
                .flatten()
            {
                summary.push_str(&format!(" Limit: {limit}."));
            }
        }
        Self {
            wanted,
            hardware_most,
            slots,
            enough,
            summary,
            ffmpeg,
            tested_at,
        }
    }

    /// Whether this result answers a question: that many streams, with that
    /// many hardware encodes allowed, on that ffmpeg.
    pub fn answers(&self, asked: &Asked, ffmpeg: &str) -> bool {
        self.wanted == asked.streams
            && self.hardware_most == asked.hardware_most
            && self.ffmpeg == ffmpeg
    }
}

/// What a self-test is asked: how many streams, and how many hardware
/// encodes it may try at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    pub streams: u32,
    pub hardware_most: u32,
}

impl Asked {
    /// From the configuration, or None when no number of streams is set.
    pub fn from_settings(
        settings: Option<&crate::core::config::TranscodeSettings>,
    ) -> Option<Self> {
        let settings = settings?;
        Some(Self::new(settings.streams?, settings.hardware_most))
    }

    pub fn new(streams: u32, hardware_most: Option<u32>) -> Self {
        Self {
            streams: streams.clamp(1, MOST_STREAMS),
            hardware_most: hardware_most.unwrap_or(HARDWARE_MOST).min(MOST_STREAMS),
        }
    }

    /// What is asked when no number of streams is set: as many as the
    /// built-in slots allow.
    pub fn unset(hardware_most: Option<u32>) -> Self {
        Self::new(DEFAULT_SLOTS.total as u32, hardware_most)
    }

    /// What the configuration asks, with or without a number of streams.
    pub fn of(settings: Option<&crate::core::config::TranscodeSettings>) -> Self {
        Self::from_settings(settings)
            .unwrap_or_else(|| Self::unset(settings.and_then(|t| t.hardware_most)))
    }
}

/// Slots to run with: a stored result when it answers what is asked with
/// this ffmpeg and found at least one slot, and the built-in slots otherwise.
pub fn slots_for(asked: &Asked, stored: Option<&CapacityReport>, ffmpeg: &str) -> Slots {
    match stored {
        Some(report) if report.answers(asked, ffmpeg) && report.slots.total > 0 => report.slots,
        _ => DEFAULT_SLOTS,
    }
}

/// First line of `ffmpeg -version`, or empty when ffmpeg does not run.
pub async fn ffmpeg_version() -> String {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .await
        .ok()
        .and_then(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .map(str::to_string)
        })
        .unwrap_or_default()
}

fn hardware_args(clip: &Path) -> Vec<String> {
    let clip = clip.to_string_lossy().to_string();
    [
        "-nostdin",
        "-loglevel",
        "error",
        "-vaapi_device",
        VAAPI_DEVICE,
        "-i",
        &clip,
        "-map",
        "0:v:0",
        "-map",
        "0:a:0",
        "-vf",
        "format=nv12,hwupload",
        "-c:v",
        "h264_vaapi",
        "-qp",
        "24",
        "-c:a",
        "aac",
        "-ac",
        "2",
        "-b:a",
        "192k",
        "-f",
        "null",
        "-",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn software_args(clip: &Path) -> Vec<String> {
    let clip = clip.to_string_lossy().to_string();
    [
        "-nostdin",
        "-loglevel",
        "error",
        "-i",
        &clip,
        "-map",
        "0:v:0",
        "-map",
        "0:a:0",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-preset",
        "veryfast",
        "-crf",
        "22",
        "-threads",
        "4",
        "-c:a",
        "aac",
        "-ac",
        "2",
        "-b:a",
        "192k",
        "-f",
        "null",
        "-",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Makes the test clip: 1080p at 24 frames a second, H.264 with stereo AAC,
/// from ffmpeg's own test pattern, so every run encodes the same pictures.
async fn make_clip(dir: &Path) -> Result<PathBuf, String> {
    let clip = dir.join("capacity-clip.mkv");
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!(
            "testsrc2=size=1920x1080:rate=24:duration={CLIP_SECONDS}"
        ))
        .args(["-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:duration={CLIP_SECONDS}"))
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
            "-g",
            "48",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-shortest",
        ])
        .arg(&clip)
        .output()
        .await
        .map_err(|e| format!("ffmpeg did not start: {e}"))?;
    if out.status.success() {
        Ok(clip)
    } else {
        Err(last_line(&out.stderr))
    }
}

fn last_line(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr)
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no message")
        .trim()
        .to_string()
}

/// Runs `hardware` hardware encodes and `software` software encodes of the
/// clip at once and times them.
async fn run_level(clip: &Path, hardware: u32, software: u32) -> Level {
    let give_up = std::time::Duration::from_secs_f64(CLIP_SECONDS * 4.0);
    let mut encodes = tokio::task::JoinSet::new();
    let jobs = (0..hardware)
        .map(|_| hardware_args(clip))
        .chain((0..software).map(|_| software_args(clip)));
    for args in jobs {
        encodes.spawn(async move {
            let started = std::time::Instant::now();
            let run = Command::new("ffmpeg")
                .args(&args)
                .kill_on_drop(true)
                .output();
            match tokio::time::timeout(give_up, run).await {
                Ok(Ok(out)) if out.status.success() => Ok(started.elapsed().as_secs_f64()),
                Ok(Ok(out)) => Err(last_line(&out.stderr)),
                Ok(Err(e)) => Err(format!("ffmpeg did not start: {e}")),
                Err(_) => Ok(give_up.as_secs_f64()),
            }
        });
    }
    let mut longest: f64 = 0.0;
    let mut failure = None;
    while let Some(joined) = encodes.join_next().await {
        match joined {
            Ok(Ok(seconds)) => longest = longest.max(seconds),
            Ok(Err(reason)) => failure = Some(reason),
            Err(e) => failure = Some(e.to_string()),
        }
    }
    if let Some(reason) = failure {
        return Level::Failed { reason };
    }
    let slowest = CLIP_SECONDS / longest.max(0.001);
    if slowest >= NEEDED_SPEED {
        Level::Passed { slowest }
    } else {
        Level::TooSlow { slowest }
    }
}

/// The self-test: makes the clip, searches the levels, and reports.
pub async fn self_test(asked: Asked) -> CapacityReport {
    let wanted = asked.streams;
    let ffmpeg = ffmpeg_version().await;
    let tested_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let dir = std::env::temp_dir().join(format!("whatson-capacity-{}", std::process::id()));
    let _ = tokio::fs::create_dir_all(&dir).await;
    let report = match make_clip(&dir).await {
        Ok(clip) => {
            let hardware_most = if Path::new(VAAPI_DEVICE).exists() {
                asked.hardware_most
            } else {
                0
            };
            let found = find_capacity(wanted, hardware_most, |hardware, software| {
                let clip = clip.clone();
                async move {
                    let level = run_level(&clip, hardware, software).await;
                    info!("capacity test: {hardware} hardware + {software} software: {level:?}");
                    level
                }
            })
            .await;
            CapacityReport::from_found(wanted, asked.hardware_most, &found, ffmpeg, tested_at)
        }
        Err(reason) => CapacityReport {
            wanted,
            hardware_most: asked.hardware_most,
            slots: Slots {
                hardware: 0,
                software: 0,
                total: 0,
            },
            enough: false,
            summary: format!("The test clip could not be made: {reason}."),
            ffmpeg,
            tested_at,
        },
    };
    let _ = tokio::fs::remove_dir_all(&dir).await;
    report
}

/// Where a result is kept: beside the database.
pub fn report_file(database: &Path) -> Option<PathBuf> {
    database
        .parent()
        .map(|dir| dir.join("transcode_capacity.json"))
}

pub async fn load_report(path: &Path) -> Option<CapacityReport> {
    let bytes = tokio::fs::read(path).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Writes a result (temp file and rename). A failure warns and nothing else.
pub async fn save_report(path: &Path, report: &CapacityReport) {
    let Ok(json) = serde_json::to_vec_pretty(report) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = tokio::fs::write(&tmp, &json).await {
        warn!("capacity result not saved: {}", e);
        return;
    }
    if let Err(e) = tokio::fs::rename(&tmp, path).await {
        warn!("capacity result not saved: {}", e);
    }
}

/// Runs the self-test for a running server, keeps its result and resizes
/// the gate. Answers None when a test is already running.
pub async fn test_and_apply(state: &AppState, asked: Asked) -> Option<CapacityReport> {
    if state.capacity_testing.swap(true, Ordering::SeqCst) {
        return None;
    }
    let report = self_test(asked).await;
    info!("capacity test: {}", report.summary);
    if let Some(path) = report_file(&state.config.app.resolved_database_path()) {
        save_report(&path, &report).await;
    }
    if report.slots.total > 0 {
        state.transcode.resize(report.slots);
    }
    *state.capacity_report.write().await = Some(report.clone());
    state.capacity_testing.store(false, Ordering::SeqCst);
    Some(report)
}

/// At startup: use a stored result that still answers the setting, and run
/// the self-test in the background when a set number of streams has none
/// yet. With no number set, no test starts.
pub async fn start(state: &AppState) {
    let settings = state.config.app.transcode.as_ref();
    let configured = Asked::from_settings(settings);
    let asked = Asked::of(settings);
    let ffmpeg = ffmpeg_version().await;
    let stored = match report_file(&state.config.app.resolved_database_path()) {
        Some(path) => load_report(&path).await,
        None => None,
    };
    let slots = slots_for(&asked, stored.as_ref(), &ffmpeg);
    state.transcode.resize(slots);
    info!(
        "Transcode slots: {} hardware, {} software, {} in all",
        slots.hardware, slots.software, slots.total
    );
    if stored
        .as_ref()
        .is_some_and(|report| report.answers(&asked, &ffmpeg))
    {
        *state.capacity_report.write().await = stored;
        return;
    }
    if configured.is_none() {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        // Let startup work settle, and stay out of a viewer's way.
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        if state.active_stream_count() > 0 {
            warn!("capacity test put off: someone is watching. Run it from the Config page.");
            return;
        }
        info!(
            "capacity test: no result yet for {} wanted streams, testing now",
            asked.streams
        );
        test_and_apply(&state, asked).await;
    });
}

/// What GET /api/transcode/capacity answers.
#[derive(Debug, Serialize)]
pub struct CapacityStatus {
    /// Streams asked for in the configuration that runs.
    pub wanted: Option<u32>,
    /// Slots in use for new streams.
    pub slots: Slots,
    /// Last self-test result, if any.
    pub report: Option<CapacityReport>,
    /// A self-test is running now.
    pub testing: bool,
    /// Encodes that viewers of one channel share right now (#121).
    pub shared_encodes: usize,
}

/// GET /api/transcode/capacity
pub async fn get_capacity(State(state): State<AppState>) -> Json<CapacityStatus> {
    Json(CapacityStatus {
        wanted: state.config.app.transcode.as_ref().and_then(|t| t.streams),
        slots: state.transcode.slots(),
        report: state.capacity_report.read().await.clone(),
        testing: state.capacity_testing.load(Ordering::SeqCst),
        shared_encodes: state.shared_encodes.running(),
    })
}

#[derive(Debug, Deserialize)]
pub struct SelfTestRequest {
    /// Streams to test for. Without it, the configured number.
    #[serde(default)]
    pub streams: Option<u32>,
}

/// POST /api/transcode/selftest — runs the self-test now and answers with
/// its result. 409 while someone is watching or a test is running, since a
/// test loads the machine and its numbers would be wrong beside real work.
pub async fn post_selftest(
    State(state): State<AppState>,
    Json(request): Json<SelfTestRequest>,
) -> Result<Json<CapacityReport>, StatusCode> {
    if state.active_stream_count() > 0 {
        return Err(StatusCode::CONFLICT);
    }
    let settings = state.config.app.transcode.as_ref();
    let asked = match request.streams {
        Some(streams) => Asked::new(streams, settings.and_then(|t| t.hardware_most)),
        None => Asked::of(settings),
    };
    test_and_apply(&state, asked)
        .await
        .map(Json)
        .ok_or(StatusCode::CONFLICT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine whose hardware encoder takes `sessions` at once, and whose
    /// CPU keeps `cpu` units of work at speed: a software encode is two
    /// units and a hardware encode one, for its decode.
    async fn machine(wanted: u32, hardware_most: u32, sessions: u32, cpu: u32) -> Found {
        find_capacity(wanted, hardware_most, |hardware, software| async move {
            if hardware > sessions {
                Level::Failed {
                    reason: "no free session".into(),
                }
            } else if hardware + 2 * software > cpu {
                Level::TooSlow { slowest: 0.9 }
            } else {
                Level::Passed { slowest: 2.0 }
            }
        })
        .await
    }

    fn report(wanted: u32, found: &Found) -> CapacityReport {
        CapacityReport::from_found(wanted, 12, found, "ffmpeg n".into(), "t".into())
    }

    #[tokio::test]
    async fn test_three_climbs_size_three_counts() {
        // Two GPU sessions and a CPU good for four software encodes: five
        // wanted. Beside two hardware encodes the CPU has room for three.
        let found = machine(5, 12, 2, 8).await;
        assert_eq!(
            found.slots,
            Slots {
                hardware: 2,
                software: 4,
                total: 5
            }
        );
        assert!(found
            .hardware_limit
            .as_deref()
            .unwrap()
            .contains("no free session"));
        let report = report(5, &found);
        assert!(report.enough);
        assert!(report.summary.starts_with("This machine runs 5 of 5"));
    }

    #[tokio::test]
    async fn test_shortfall_names_what_limited_it() {
        // Six wanted. Two sessions, and a CPU good for two software encodes
        // alone, one beside the hardware ones.
        let found = machine(6, 12, 2, 4).await;
        assert_eq!(
            found.slots,
            Slots {
                hardware: 2,
                software: 2,
                total: 3
            }
        );
        let report = report(6, &found);
        assert!(!report.enough);
        assert!(report.summary.starts_with("This machine runs 3 of 6"));
        assert!(report.summary.contains("no free session"));
        assert!(report.summary.contains("0.9 times realtime"));
    }

    #[tokio::test]
    async fn test_software_keeps_its_own_count_when_hardware_is_enough() {
        // Two wanted and a GPU that takes both: subtitles still need the
        // CPU, so its count is measured alone, and the total stays at two.
        let found = machine(2, 12, 4, 8).await;
        assert_eq!(
            found.slots,
            Slots {
                hardware: 2,
                software: 2,
                total: 2
            }
        );
        assert!(report(2, &found).enough);
    }

    #[tokio::test]
    async fn test_no_hardware_encoder_is_software_only() {
        let found = machine(3, 0, 0, 4).await;
        assert_eq!(
            found.slots,
            Slots {
                hardware: 0,
                software: 2,
                total: 2
            }
        );
        assert_eq!(
            found.hardware_limit.as_deref(),
            Some("no hardware encoder was found")
        );
    }

    #[tokio::test]
    async fn test_hardware_is_never_tried_past_its_most() {
        // A GPU that would take five sessions, and a test allowed two: the
        // third is never started.
        let mut most_hardware_seen = 0;
        let found = find_capacity(5, 2, |hardware, software| {
            most_hardware_seen = most_hardware_seen.max(hardware);
            async move {
                if hardware + 2 * software > 8 {
                    Level::TooSlow { slowest: 1.0 }
                } else {
                    Level::Passed { slowest: 3.0 }
                }
            }
        })
        .await;
        assert_eq!(most_hardware_seen, 2);
        assert_eq!(
            found.slots,
            Slots {
                hardware: 2,
                software: 4,
                total: 5
            }
        );
        assert!(found
            .hardware_limit
            .as_deref()
            .unwrap()
            .contains("tried up to 2"));
    }

    #[test]
    fn test_asked_defaults_and_bounds() {
        assert_eq!(
            Asked::new(4, None),
            Asked {
                streams: 4,
                hardware_most: HARDWARE_MOST
            }
        );
        assert_eq!(Asked::new(0, None).streams, 1);
        assert_eq!(Asked::new(99, Some(99)).streams, MOST_STREAMS);
        assert_eq!(Asked::new(99, Some(99)).hardware_most, MOST_STREAMS);
        assert_eq!(Asked::from_settings(None), None);
    }

    #[test]
    fn test_no_number_of_streams_asks_for_the_built_in_number() {
        // #336
        use crate::core::config::TranscodeSettings;
        let built_in = Asked {
            streams: DEFAULT_SLOTS.total as u32,
            hardware_most: HARDWARE_MOST,
        };
        assert_eq!(Asked::of(None), built_in);
        let sharing_only = TranscodeSettings {
            share_channel_encodes: true,
            ..Default::default()
        };
        assert_eq!(Asked::of(Some(&sharing_only)), built_in);
        let limited = TranscodeSettings {
            hardware_most: Some(1),
            ..Default::default()
        };
        assert_eq!(Asked::of(Some(&limited)).hardware_most, 1);
        let set = TranscodeSettings {
            streams: Some(3),
            ..Default::default()
        };
        assert_eq!(Asked::of(Some(&set)), Asked::new(3, None));

        // A result of a test for the built-in number is used with no number set.
        let report = CapacityReport {
            wanted: built_in.streams,
            hardware_most: built_in.hardware_most,
            slots: Slots {
                hardware: 2,
                software: 5,
                total: 5,
            },
            enough: true,
            summary: String::new(),
            ffmpeg: "ffmpeg version n9".into(),
            tested_at: String::new(),
        };
        assert_eq!(
            slots_for(&Asked::of(None), Some(&report), "ffmpeg version n9"),
            report.slots
        );
        assert_eq!(
            slots_for(&Asked::of(Some(&set)), Some(&report), "ffmpeg version n9"),
            DEFAULT_SLOTS
        );
    }

    #[test]
    fn test_stored_result_is_used_only_for_what_it_measured() {
        let report = CapacityReport {
            wanted: 4,
            hardware_most: 3,
            slots: Slots {
                hardware: 3,
                software: 2,
                total: 4,
            },
            enough: true,
            summary: String::new(),
            ffmpeg: "ffmpeg version n9".into(),
            tested_at: String::new(),
        };
        let stored = Some(&report);
        let same = Asked::new(4, Some(3));
        assert_eq!(slots_for(&same, stored, "ffmpeg version n9"), report.slots);
        // Another number wanted, another hardware most, another ffmpeg, or
        // no number set: built-in slots.
        for (asked, ffmpeg) in [
            (Asked::new(5, Some(3)), "ffmpeg version n9"),
            (Asked::new(4, Some(2)), "ffmpeg version n9"),
            (same, "ffmpeg version n10"),
            (Asked::of(None), "ffmpeg version n9"),
        ] {
            assert_eq!(slots_for(&asked, stored, ffmpeg), DEFAULT_SLOTS);
        }
        assert_eq!(slots_for(&same, None, "ffmpeg version n9"), DEFAULT_SLOTS);
    }

    #[test]
    fn test_gate_hands_out_encoder_slots_inside_the_total() {
        let gate = TranscodeGate::new(Slots {
            hardware: 1,
            software: 2,
            total: 2,
        });
        let first = gate.try_hardware();
        assert!(first.is_some());
        // The hardware encoder is full.
        assert!(gate.try_hardware().is_none());
        let second = gate.try_software();
        assert!(second.is_some());
        // The CPU has a slot left, and the total does not.
        assert!(gate.try_software().is_none());

        // A place comes back whole when its encode ends, and a refusal
        // keeps nothing.
        drop(first);
        assert!(gate.try_software().is_some());

        gate.resize(Slots {
            hardware: 0,
            software: 1,
            total: 1,
        });
        assert!(gate.try_hardware().is_none());
        assert!(gate.try_software().is_some());
        assert_eq!(gate.slots().total, 1);
    }

    #[test]
    fn test_built_in_slots_allow_what_the_fixed_counts_did() {
        // Two hardware and three software at once, as before #324.
        let gate = TranscodeGate::new(DEFAULT_SLOTS);
        let held: Vec<_> = (0..2)
            .map(|_| gate.try_hardware())
            .chain((0..3).map(|_| gate.try_software()))
            .collect();
        assert!(held.iter().all(Option::is_some));
        assert!(gate.try_software().is_none());
    }
}
