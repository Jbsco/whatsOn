/*******************************************************************************
 *  Transcode capacity - how many encodes this machine carries (#324)
 *
 *  A server is told how many hardware and software encodes it should run at
 *  once. Its self-test runs one fixed clip through the real encoders, several
 *  at a time, and sizes the slots from what it measures.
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

/// Slots when no numbers are asked for: what the code had fixed before this
/// setting existed.
pub const DEFAULT_SLOTS: Slots = Slots {
    hardware: 2,
    software: 3,
    total: 5,
};

/// Most encodes of one kind a setting may ask for and a self-test will try.
pub const MOST_ENCODES: u32 = 12;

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
    /// Why both kinds together took no more, when they stopped short.
    pub together_limit: Option<String>,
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

/// Finds how many encodes a machine runs. `run(hardware, software)` runs
/// that many encodes of each kind at once and says how it went.
///
/// Three climbs, each one more at a time:
/// 1. Hardware encodes alone, up to `asked.hardware`. Some GPU drivers fail
///    or crash past their session limit, so no more than that ever start.
/// 2. Software encodes alone, up to `asked.software`. Any stream may need
///    the CPU: subtitles are drawn there, and so is whatever the hardware
///    has no room for.
/// 3. Software encodes beside the hardware ones from step 1, up to the
///    count from step 2.
///
/// The total is what step 3 saw running together. Any mix inside the three
/// counts asks no more of the machine than a level that passed, as long as
/// a hardware encode costs the CPU less than a software one.
pub async fn find_capacity<F, Fut>(asked: Asked, mut run: F) -> Found
where
    F: FnMut(u32, u32) -> Fut,
    Fut: Future<Output = Level>,
{
    let (hardware, hardware_limit) =
        climb(asked.hardware, "hardware encodes", |count| run(count, 0)).await;
    let (software, software_limit) =
        climb(asked.software, "software encodes", |count| run(0, count)).await;
    let (beside, together_limit) = if hardware > 0 && software > 0 {
        climb(
            software,
            &format!("software encodes beside {hardware} hardware ones"),
            |count| run(hardware, count),
        )
        .await
    } else {
        (software, None)
    };

    Found {
        slots: Slots {
            hardware: hardware as usize,
            software: software as usize,
            total: (hardware + beside) as usize,
        },
        hardware_limit,
        software_limit,
        together_limit,
    }
}

/// Result of one self-test, as kept beside the database and shown to an
/// operator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapacityReport {
    /// Encodes of each kind that were asked for.
    pub asked: Asked,
    /// Slots that the test saw running at NEEDED_SPEED or better.
    pub slots: Slots,
    /// Whether those slots reach what was asked.
    pub enough: bool,
    /// A few sentences for a person.
    pub summary: String,
    /// The ffmpeg that was measured. Another version means another test.
    pub ffmpeg: String,
    /// When it ran (RFC 3339).
    pub tested_at: String,
}

impl CapacityReport {
    /// A machine with no hardware encoder is not short of one: every
    /// transcode there uses the CPU.
    fn from_found(
        asked: Asked,
        hardware_present: bool,
        found: &Found,
        ffmpeg: String,
        tested_at: String,
    ) -> Self {
        let slots = found.slots;
        let hardware_wanted = if hardware_present { asked.hardware } else { 0 };
        let enough = slots.hardware as u32 >= hardware_wanted
            && slots.software as u32 >= asked.software
            && slots.total as u32 >= hardware_wanted + asked.software;
        let mut summary = if !hardware_present {
            "No hardware encoder was found, so every transcode uses the CPU.".to_string()
        } else if asked.hardware == 0 {
            "Hardware encodes are off.".to_string()
        } else {
            format!(
                "Hardware encodes: {} of {} wanted.",
                slots.hardware, asked.hardware
            )
        };
        summary.push_str(&format!(
            " Software encodes: {} of {} wanted.",
            slots.software, asked.software
        ));
        if slots.hardware > 0 {
            summary.push_str(&format!(" Both kinds together: {} at once.", slots.total));
        }
        if !enough {
            for limit in [
                &found.hardware_limit,
                &found.software_limit,
                &found.together_limit,
            ]
            .into_iter()
            .flatten()
            {
                summary.push_str(&format!(" Limit: {limit}."));
            }
        }
        Self {
            asked,
            slots,
            enough,
            summary,
            ffmpeg,
            tested_at,
        }
    }

    /// Whether this result answers a question: those numbers, on that
    /// ffmpeg.
    pub fn answers(&self, asked: &Asked, ffmpeg: &str) -> bool {
        self.asked == *asked && self.ffmpeg == ffmpeg
    }
}

/// What a self-test is asked: how many encodes of each kind should run at
/// once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub hardware: u32,
    pub software: u32,
}

impl Asked {
    /// A number that is not given is the built-in one. Software is at least
    /// 1: burned-in subtitles need the CPU.
    pub fn new(hardware: Option<u32>, software: Option<u32>) -> Self {
        Self {
            hardware: hardware
                .unwrap_or(DEFAULT_SLOTS.hardware as u32)
                .min(MOST_ENCODES),
            software: software
                .unwrap_or(DEFAULT_SLOTS.software as u32)
                .clamp(1, MOST_ENCODES),
        }
    }

    /// What the configuration asks.
    pub fn of(settings: Option<&crate::core::config::TranscodeSettings>) -> Self {
        Self::new(
            settings.and_then(|t| t.hardware),
            settings.and_then(|t| t.software),
        )
    }

    /// Whether the configuration sets a number at all.
    pub fn is_set(settings: Option<&crate::core::config::TranscodeSettings>) -> bool {
        settings.is_some_and(|t| t.hardware.is_some() || t.software.is_some())
    }
}

/// Slots to run with: a stored result when it answers what is asked with
/// this ffmpeg and found at least one slot. Otherwise the built-in slots,
/// and never more of a kind than is asked.
pub fn slots_for(asked: &Asked, stored: Option<&CapacityReport>, ffmpeg: &str) -> Slots {
    match stored {
        Some(report) if report.answers(asked, ffmpeg) && report.slots.total > 0 => report.slots,
        _ => {
            let hardware = DEFAULT_SLOTS.hardware.min(asked.hardware as usize);
            let software = DEFAULT_SLOTS.software.min(asked.software as usize);
            Slots {
                hardware,
                software,
                total: DEFAULT_SLOTS.total.min(hardware + software),
            }
        }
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
    let ffmpeg = ffmpeg_version().await;
    let tested_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let dir = std::env::temp_dir().join(format!("whatson-capacity-{}", std::process::id()));
    let _ = tokio::fs::create_dir_all(&dir).await;
    let hardware_present = Path::new(VAAPI_DEVICE).exists();
    let report = match make_clip(&dir).await {
        Ok(clip) => {
            let tried = Asked {
                hardware: if hardware_present { asked.hardware } else { 0 },
                ..asked
            };
            let found = find_capacity(tried, |hardware, software| {
                let clip = clip.clone();
                async move {
                    let level = run_level(&clip, hardware, software).await;
                    info!("capacity test: {hardware} hardware + {software} software: {level:?}");
                    level
                }
            })
            .await;
            CapacityReport::from_found(asked, hardware_present, &found, ffmpeg, tested_at)
        }
        Err(reason) => CapacityReport {
            asked,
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

/// Runs the self-test for a running server and keeps its result. The gate is
/// resized when the test was for the numbers that the server runs with.
/// Answers None when a test is already running.
pub async fn test_and_apply(state: &AppState, asked: Asked) -> Option<CapacityReport> {
    if state.capacity_testing.swap(true, Ordering::SeqCst) {
        return None;
    }
    let report = self_test(asked).await;
    info!("capacity test: {}", report.summary);
    if let Some(path) = report_file(&state.config.app.resolved_database_path()) {
        save_report(&path, &report).await;
    }
    if report.slots.total > 0 && asked == Asked::of(state.config.app.transcode.as_ref()) {
        state.transcode.resize(report.slots);
    }
    *state.capacity_report.write().await = Some(report.clone());
    state.capacity_testing.store(false, Ordering::SeqCst);
    Some(report)
}

/// At startup: use a stored result that still answers the setting, and run
/// the self-test in the background when a set number has none yet. With no
/// number set, no test starts.
pub async fn start(state: &AppState) {
    let settings = state.config.app.transcode.as_ref();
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
    if !Asked::is_set(settings) {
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
            "capacity test: no result yet for {} hardware and {} software encodes, testing now",
            asked.hardware, asked.software
        );
        test_and_apply(&state, asked).await;
    });
}

/// What GET /api/transcode/capacity answers.
#[derive(Debug, Serialize)]
pub struct CapacityStatus {
    /// Numbers asked for in the configuration that runs, when it sets any.
    pub wanted: Option<Asked>,
    /// Slots in use for new streams.
    pub slots: Slots,
    /// Last self-test result, if any.
    pub report: Option<CapacityReport>,
    /// Whether that result is for the numbers that the server runs with.
    pub report_in_use: bool,
    /// A self-test is running now.
    pub testing: bool,
    /// Encodes that viewers of one channel share right now (#121).
    pub shared_encodes: usize,
}

/// GET /api/transcode/capacity
pub async fn get_capacity(State(state): State<AppState>) -> Json<CapacityStatus> {
    let settings = state.config.app.transcode.as_ref();
    let asked = Asked::of(settings);
    let report = state.capacity_report.read().await.clone();
    Json(CapacityStatus {
        wanted: Asked::is_set(settings).then_some(asked),
        slots: state.transcode.slots(),
        report_in_use: report.as_ref().is_some_and(|r| r.asked == asked),
        report,
        testing: state.capacity_testing.load(Ordering::SeqCst),
        shared_encodes: state.shared_encodes.running(),
    })
}

/// Numbers to test for. One that is not given is the built-in one.
#[derive(Debug, Deserialize)]
pub struct Numbers {
    #[serde(default)]
    pub hardware: Option<u32>,
    #[serde(default)]
    pub software: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct SelfTestRequest {
    /// Numbers to test for in place of the configured ones, so that an
    /// operator can try them before saving them.
    #[serde(default)]
    pub numbers: Option<Numbers>,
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
    let asked = match request.numbers {
        Some(numbers) => Asked::new(numbers.hardware, numbers.software),
        None => Asked::of(state.config.app.transcode.as_ref()),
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
    async fn machine(asked: Asked, sessions: u32, cpu: u32) -> Found {
        find_capacity(asked, |hardware, software| async move {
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

    fn report(asked: Asked, found: &Found) -> CapacityReport {
        CapacityReport::from_found(asked, true, found, "ffmpeg n".into(), "t".into())
    }

    #[tokio::test]
    async fn test_a_machine_that_runs_all_that_is_wanted() {
        let asked = Asked {
            hardware: 2,
            software: 3,
        };
        let found = machine(asked, 4, 8).await;
        assert_eq!(
            found.slots,
            Slots {
                hardware: 2,
                software: 3,
                total: 5
            }
        );
        let report = report(asked, &found);
        assert!(report.enough);
        assert_eq!(
            report.summary,
            "Hardware encodes: 2 of 2 wanted. Software encodes: 3 of 3 wanted. Both kinds together: 5 at once."
        );
    }

    #[tokio::test]
    async fn test_three_climbs_size_three_counts() {
        // Two GPU sessions and a CPU good for four software encodes. Beside
        // two hardware encodes the CPU has room for three.
        let asked = Asked {
            hardware: 2,
            software: 4,
        };
        let found = machine(asked, 2, 8).await;
        assert_eq!(
            found.slots,
            Slots {
                hardware: 2,
                software: 4,
                total: 5
            }
        );
        assert_eq!(found.hardware_limit, None);
        assert_eq!(found.software_limit, None);
        let report = report(asked, &found);
        assert!(!report.enough);
        assert_eq!(
            report.summary,
            "Hardware encodes: 2 of 2 wanted. Software encodes: 4 of 4 wanted. Both kinds together: 5 at once. Limit: 4 software encodes beside 2 hardware ones at once ran at 0.9 times realtime."
        );
    }

    #[tokio::test]
    async fn test_shortfall_names_what_limited_it() {
        // Four hardware and three software wanted. Two sessions, and a CPU
        // good for two software encodes alone, one beside the hardware ones.
        let asked = Asked {
            hardware: 4,
            software: 3,
        };
        let found = machine(asked, 2, 4).await;
        assert_eq!(
            found.slots,
            Slots {
                hardware: 2,
                software: 2,
                total: 3
            }
        );
        let report = report(asked, &found);
        assert!(!report.enough);
        assert!(report.summary.starts_with(
            "Hardware encodes: 2 of 4 wanted. Software encodes: 2 of 3 wanted. Both kinds together: 3 at once."
        ));
        assert!(report.summary.contains("no free session"));
        assert!(report.summary.contains("0.9 times realtime"));
    }

    #[tokio::test]
    async fn test_hardware_is_never_tried_past_its_number() {
        // A GPU that would take five sessions, with two wanted: the third
        // is never started.
        let mut most_hardware_seen = 0;
        let found = find_capacity(
            Asked {
                hardware: 2,
                software: 4,
            },
            |hardware, software| {
                most_hardware_seen = most_hardware_seen.max(hardware);
                async move {
                    if hardware + 2 * software > 8 {
                        Level::TooSlow { slowest: 1.0 }
                    } else {
                        Level::Passed { slowest: 3.0 }
                    }
                }
            },
        )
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
        assert_eq!(found.hardware_limit, None);
    }

    #[tokio::test]
    async fn test_hardware_off_is_software_only() {
        let asked = Asked {
            hardware: 0,
            software: 3,
        };
        let mut most_hardware_seen = 0;
        let found = find_capacity(asked, |hardware, software| {
            most_hardware_seen = most_hardware_seen.max(hardware);
            async move {
                if 2 * software > 4 {
                    Level::TooSlow { slowest: 0.9 }
                } else {
                    Level::Passed { slowest: 2.0 }
                }
            }
        })
        .await;
        assert_eq!(most_hardware_seen, 0);
        assert_eq!(
            found.slots,
            Slots {
                hardware: 0,
                software: 2,
                total: 2
            }
        );
        let report = report(asked, &found);
        assert!(!report.enough);
        assert!(report.summary.starts_with(
            "Hardware encodes are off. Software encodes: 2 of 3 wanted. Limit: 3 software encodes at once"
        ));
    }

    #[tokio::test]
    async fn test_a_machine_with_no_hardware_encoder_is_not_short_of_one() {
        // What self_test does there: it tries no hardware encode, and
        // reports against what was asked.
        let asked = Asked {
            hardware: 2,
            software: 2,
        };
        let found = machine(
            Asked {
                hardware: 0,
                ..asked
            },
            0,
            8,
        )
        .await;
        let report =
            CapacityReport::from_found(asked, false, &found, "ffmpeg n".into(), "t".into());
        assert_eq!(report.asked, asked);
        assert_eq!(
            report.slots,
            Slots {
                hardware: 0,
                software: 2,
                total: 2
            }
        );
        assert!(report.enough);
        assert_eq!(
            report.summary,
            "No hardware encoder was found, so every transcode uses the CPU. Software encodes: 2 of 2 wanted."
        );
    }

    #[test]
    fn test_asked_defaults_and_bounds() {
        assert_eq!(
            Asked::new(None, None),
            Asked {
                hardware: 2,
                software: 3
            }
        );
        assert_eq!(
            Asked::new(Some(4), None),
            Asked {
                hardware: 4,
                software: 3
            }
        );
        assert_eq!(
            Asked::new(None, Some(5)),
            Asked {
                hardware: 2,
                software: 5
            }
        );
        assert_eq!(
            Asked::new(Some(0), Some(0)),
            Asked {
                hardware: 0,
                software: 1
            }
        );
        assert_eq!(
            Asked::new(Some(99), Some(99)),
            Asked {
                hardware: MOST_ENCODES,
                software: MOST_ENCODES
            }
        );
    }

    #[test]
    fn test_what_a_configuration_asks() {
        use crate::core::config::TranscodeSettings;
        let built_in = Asked::new(None, None);
        assert_eq!(Asked::of(None), built_in);
        assert!(!Asked::is_set(None));
        let sharing_only = TranscodeSettings {
            share_channel_encodes: true,
            ..Default::default()
        };
        assert_eq!(Asked::of(Some(&sharing_only)), built_in);
        assert!(!Asked::is_set(Some(&sharing_only)));
        let both = TranscodeSettings {
            hardware: Some(2),
            software: Some(5),
            ..Default::default()
        };
        assert_eq!(
            Asked::of(Some(&both)),
            Asked {
                hardware: 2,
                software: 5
            }
        );
        assert!(Asked::is_set(Some(&both)));
        let one = TranscodeSettings {
            software: Some(4),
            ..Default::default()
        };
        assert_eq!(
            Asked::of(Some(&one)),
            Asked {
                hardware: 2,
                software: 4
            }
        );
        assert!(Asked::is_set(Some(&one)));
    }

    #[test]
    fn test_stored_result_is_used_only_for_what_it_measured() {
        let asked = Asked {
            hardware: 3,
            software: 4,
        };
        let report = CapacityReport {
            asked,
            slots: Slots {
                hardware: 3,
                software: 2,
                total: 4,
            },
            enough: false,
            summary: String::new(),
            ffmpeg: "ffmpeg version n9".into(),
            tested_at: String::new(),
        };
        let stored = Some(&report);
        assert_eq!(slots_for(&asked, stored, "ffmpeg version n9"), report.slots);
        // Other numbers, another ffmpeg, or no number set: built-in slots.
        for (other, ffmpeg) in [
            (
                Asked {
                    hardware: 3,
                    software: 5,
                },
                "ffmpeg version n9",
            ),
            (
                Asked {
                    hardware: 2,
                    software: 4,
                },
                "ffmpeg version n9",
            ),
            (asked, "ffmpeg version n10"),
            (Asked::of(None), "ffmpeg version n9"),
        ] {
            assert_eq!(slots_for(&other, stored, ffmpeg), DEFAULT_SLOTS);
        }
        assert_eq!(slots_for(&asked, None, "ffmpeg version n9"), DEFAULT_SLOTS);
        // With no result yet, hardware that is turned off stays off.
        let software_only = Asked {
            hardware: 0,
            software: 1,
        };
        assert_eq!(
            slots_for(&software_only, stored, "ffmpeg version n9"),
            Slots {
                hardware: 0,
                software: 1,
                total: 1
            }
        );

        // #336: with no number set, a result for the built-in numbers is used.
        let built_in = CapacityReport {
            asked: Asked::of(None),
            slots: Slots {
                hardware: 2,
                software: 3,
                total: 4,
            },
            ..report.clone()
        };
        assert_eq!(
            slots_for(&Asked::of(None), Some(&built_in), "ffmpeg version n9"),
            built_in.slots
        );
    }

    #[test]
    fn test_a_result_kept_for_a_number_of_streams_is_not_read() {
        let old = r#"{"wanted":5,"hardware_most":2,"slots":{"hardware":2,"software":5,"total":5},"enough":true,"summary":"s","ffmpeg":"f","tested_at":"t"}"#;
        assert!(serde_json::from_str::<CapacityReport>(old).is_err());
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
