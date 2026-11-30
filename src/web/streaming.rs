/*******************************************************************************
 *  Streaming - HTTP media streaming via ffmpeg transmux
 *
 *  Transmuxes any container (MKV, AVI, etc.) to fragmented MP4 on the fly
 *  using `ffmpeg -c copy`. No re-encoding — just repackages the container
 *  into a format browsers play natively. Seeks to the executor's current
 *  offset via `-ss` so clients receive the live position immediately.
 *
 *  Supports per-channel audio track and subtitle selection:
 *  - Audio: selects the track matching `audio_language` from channel config
 *  - Subtitles: burns text subs (ASS/SRT) into the video stream via ffmpeg
 *    filter; bitmap subs (PGS) use overlay filter. Both require transcoding.
 ******************************************************************************/

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::Response,
};
use chrono::Utc;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path as FilePath;
use std::process::Stdio;
use tokio::process::Command;
use tokio_util::io::ReaderStream;
use tracing::{info, warn};

use crate::web::AppState;

// Encoder slots live in the state's TranscodeGate (#324). Hardware sessions
// are few: a GPU driver refuses or crashes past its limit, and streams over
// that fall back to the CPU. Software encodes are limited too, since each
// 1080p libx264 encode takes several cores and 1 to 2 GB of memory.

/// Query parameters for the stream endpoint
#[derive(Debug, Deserialize, Default)]
pub struct StreamParams {
    /// Cache-buster (the player sends Date.now() — must hold ms epochs;
    /// as a u32 this overflowed and axum 400'd EVERY transition reload)
    pub r: Option<u64>,
    /// Force full transcode (for mobile compatibility testing)
    pub transcode: Option<String>,
    /// Output format: "mp4" (default fMP4), "ts" (MPEG-TS), or "webm"
    pub format: Option<String>,
    /// Override resolution (e.g. "720p", "480p"). Clamped to channel max.
    pub res: Option<String>,
    /// Override audio track by ABSOLUTE stream index (from /tracks)
    pub audio: Option<usize>,
    /// Override subtitle track: absolute stream index, or "none" to disable
    pub sub: Option<String>,
    /// #73: VOD seek offset in seconds — honored for the ad-hoc queue only.
    /// The queue player owns its timeline; each seek opens a fresh session
    /// from this offset. Broadcast channels ignore it (wall-clock rules).
    pub start: Option<f64>,
    /// #113: the viewing-lease uid of a web queue viewer. While that lease
    /// is fresh the viewer is counted by it, and this stream takes no guard.
    pub viewing: Option<String>,
    /// #120: whose queue the queue channel means. Without it, the queue
    /// that everyone shares.
    pub session: Option<String>,
    /// #119: the build identity of the web bundle that asks. A bundle from
    /// another build than this server is refused; requests without the tag
    /// (other players, command-line tools) are served as before.
    pub b: Option<String>,
}

/// #119: whether a request's build tag belongs to another build than `server`.
fn stale_bundle(tag: Option<&str>, server: &str) -> bool {
    tag.is_some_and(|b| b != server)
}

/// Determine MIME type from file extension
pub fn mime_from_path(path: &FilePath) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .as_deref()
    {
        Some("mp4") => "video/mp4",
        Some("m4v") => "video/mp4",
        Some("mkv") => "video/x-matroska",
        Some("webm") => "video/webm",
        Some("avi") => "video/x-msvideo",
        Some("mov") => "video/quicktime",
        Some("ts") => "video/mp2t",
        _ => "application/octet-stream",
    }
}

/// Parse a Range header value like "bytes=0-1023" into (start, optional_end)
pub fn parse_range(range_header: &str, file_size: u64) -> Option<(u64, u64)> {
    let range_str = range_header.strip_prefix("bytes=")?;
    let (start_str, end_str) = range_str.split_once('-')?;

    let start: u64 = start_str.parse().ok()?;
    if start >= file_size {
        return None;
    }

    let end: u64 = if end_str.is_empty() {
        file_size - 1
    } else {
        end_str.parse().ok()?
    };

    if end >= file_size || end < start {
        return None;
    }

    Some((start, end))
}

// ── Stream probing ──────────────────────────────────────────────────────────

/// Stream metadata from ffprobe
#[derive(Debug, Deserialize)]
struct ProbeStream {
    index: usize,
    codec_type: String,
    codec_name: Option<String>,
    #[serde(default)]
    pix_fmt: Option<String>,
    #[serde(default)]
    color_transfer: Option<String>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    channels: Option<u32>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct ProbeResult {
    streams: Vec<ProbeStream>,
}

/// Probe all streams in a media file
async fn probe_streams(path: &std::path::Path) -> Vec<ProbeStream> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "quiet",
            "-show_entries",
            "stream=index,codec_type,codec_name,pix_fmt,color_transfer,height,channels:stream_tags=language,title",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .await;

    match output {
        Ok(out) => {
            let json_str = String::from_utf8_lossy(&out.stdout);
            serde_json::from_str::<ProbeResult>(&json_str)
                .map(|r| r.streams)
                .unwrap_or_default()
        }
        Err(_) => Vec::new(),
    }
}

/// Determine transcode needs from probed streams (replaces the two-ffprobe approach)
fn analyze_transcode_needs(streams: &[ProbeStream]) -> (bool, bool) {
    let needs_video = streams
        .iter()
        .find(|s| s.codec_type == "video")
        .map(|s| {
            let codec = s.codec_name.as_deref().unwrap_or("");
            let pix_fmt = s.pix_fmt.as_deref().unwrap_or("");
            // Copy is only safe for H.264: browsers cannot decode MPEG-4 ASP
            // (DivX/XviD) or MPEG-2 in fMP4 — passing them through produced an
            // undecodable stream (grey frame). Also transcode high bit depth
            // (10/12-bit — no browser support).
            !matches!(codec, "h264")
                || pix_fmt.contains("10le")
                || pix_fmt.contains("10be")
                || pix_fmt.contains("12")
        })
        .unwrap_or(false);

    let needs_audio = streams
        .iter()
        .find(|s| s.codec_type == "audio")
        .map(|s| {
            let codec = s.codec_name.as_deref().unwrap_or("");
            // AAC only: MP3 copied from AVI yields malformed packets in
            // fMP4 (silent, undecodable audio); Opus-in-MP4 is spotty.
            // Audio transcode is cheap — reliability wins.
            // #93: >2 channels also forces transcode — multichannel AAC
            // (5.1/7.1) copied into fMP4 fails MSE audio-config init (the
            // grey-spinner, no-video class); we downmix to stereo below.
            !matches!(codec, "aac") || s.channels.unwrap_or(0) > 2
        })
        .unwrap_or(true);

    (needs_video, needs_audio)
}

// ── HDR sources (#131) ──────────────────────────────────────────────────────

/// Tallest picture a tone-mapped stream is encoded at. Tone-mapping works
/// on float RGB frames, and at 2160p that runs far below realtime.
const HDR_MAX_HEIGHT: u32 = 1080;

/// BT.2020 PQ or HLG in, BT.709 SDR out. Linear light is scaled so that
/// 203 nits, HDR reference white, lands on SDR white. Mobius leaves
/// everything below about 60 nits as it is and rolls highlights off above.
const TONEMAP_CHAIN: &str = "zscale=t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,\
tonemap=tonemap=mobius:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p";

/// The video stream is HDR: its transfer is PQ (HDR10, HDR10+, Dolby Vision
/// with an HDR10 base) or HLG. Shown to a browser as it is, such a picture
/// is dim and washed out.
fn is_hdr(streams: &[ProbeStream]) -> bool {
    streams
        .iter()
        .find(|s| s.codec_type == "video")
        .and_then(|s| s.color_transfer.as_deref())
        .is_some_and(|t| matches!(t, "smpte2084" | "arib-std-b67"))
}

/// Whether `ffmpeg -filters` output lists every named filter.
fn lists_filters(listing: &str, names: &[&str]) -> bool {
    names.iter().all(|name| {
        listing
            .lines()
            .any(|line| line.split_whitespace().nth(1) == Some(name))
    })
}

/// Whether this machine's ffmpeg can tone-map: it needs the zscale filter
/// (libzimg) and the tonemap filter. Asked once.
async fn tonemap_available() -> bool {
    static AVAILABLE: tokio::sync::OnceCell<bool> = tokio::sync::OnceCell::const_new();
    *AVAILABLE
        .get_or_init(|| async {
            let listing = Command::new("ffmpeg")
                .args(["-hide_banner", "-filters"])
                .output()
                .await
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            let found = lists_filters(&listing, &["zscale", "tonemap"]);
            if !found {
                warn!(
                    "ffmpeg has no zscale or tonemap filter: HDR sources stream with wrong colours"
                );
            }
            found
        })
        .await
}

/// What runs first on an HDR picture, before subtitles and encoding.
#[derive(Debug, PartialEq)]
struct HdrPlan {
    /// A scale down when the source is taller than the output, then
    /// TONEMAP_CHAIN.
    filters: String,
    /// (output height, source height) when a scale is part of `filters` and
    /// the source height is known: bitmap subtitles shrink by that ratio.
    shrink: Option<(u32, u32)>,
}

/// Plan for an HDR source `source_height` tall, with the output height that
/// the channel or the client asked for. The picture is scaled before it is
/// tone-mapped, since the cost of tone-mapping follows the pixel count.
fn hdr_plan(source_height: Option<u32>, max_height: Option<u32>) -> HdrPlan {
    let cap = max_height.map_or(HDR_MAX_HEIGHT, |h| h.min(HDR_MAX_HEIGHT));
    let scale_to = match (max_height, source_height) {
        (None, Some(h)) if h <= cap => None,
        _ => Some(cap),
    };
    match scale_to {
        Some(to) => HdrPlan {
            filters: format!("scale=-2:{to},{TONEMAP_CHAIN}"),
            shrink: source_height.filter(|h| *h != to).map(|h| (to, h)),
        },
        None => HdrPlan {
            filters: TONEMAP_CHAIN.to_string(),
            shrink: None,
        },
    }
}

/// `overlay` is "[0:v:0][0:N]overlay[vout]". With an HDR plan the picture is
/// tone-mapped first, so subtitles are drawn on SDR frames, and a subtitle
/// picture made for the source size shrinks with it.
fn hdr_overlay(overlay: &str, plan: &HdrPlan) -> String {
    let Some(rest) = overlay.strip_prefix("[0:v:0]") else {
        return overlay.to_string();
    };
    match (plan.shrink, rest.split_once("overlay")) {
        (Some((to, from)), Some((sub_pad, tail))) => format!(
            "[0:v:0]{}[hdr];{sub_pad}scale=iw*{to}/{from}:ih*{to}/{from}[sub];[hdr][sub]overlay{tail}",
            plan.filters
        ),
        _ => format!("[0:v:0]{}[hdr];[hdr]{rest}", plan.filters),
    }
}

// ── Track selection ─────────────────────────────────────────────────────────

/// Find the best audio stream matching a language preference.
/// Returns the absolute stream index for `-map 0:{index}`.
fn find_audio_stream(streams: &[ProbeStream], language: &str) -> Option<usize> {
    streams
        .iter()
        .filter(|s| s.codec_type == "audio")
        .find(|s| {
            s.tags
                .get("language")
                .map(|l| l.eq_ignore_ascii_case(language))
                .unwrap_or(false)
        })
        .map(|s| s.index)
}

/// Find the best subtitle stream matching a language preference.
/// Prefers text subs (ASS/SRT) over bitmap subs (PGS/VobSub).
/// Returns (absolute_stream_index, codec_name).
fn find_subtitle_stream(streams: &[ProbeStream], language: &str) -> Option<(usize, String)> {
    let matching: Vec<_> = streams
        .iter()
        .filter(|s| s.codec_type == "subtitle")
        .filter(|s| {
            s.tags
                .get("language")
                .map(|l| l.eq_ignore_ascii_case(language))
                .unwrap_or(false)
        })
        .collect();

    if matching.is_empty() {
        return None;
    }

    // Prefer text subs over bitmap
    let text_subs: Vec<_> = matching
        .iter()
        .filter(|s| {
            matches!(
                s.codec_name.as_deref(),
                Some("ass") | Some("ssa") | Some("srt") | Some("subrip") | Some("webvtt")
            )
        })
        .collect();

    // Among text subs, prefer "Full" or "Dialog" tracks over "Signs" or partial tracks.
    // Common anime convention: "Signs / Songs" = typesetting only, "Full" = dialogue + signs.
    let best_text = if text_subs.len() > 1 {
        text_subs
            .iter()
            .find(|s| {
                s.tags
                    .get("title")
                    .map(|t| {
                        let t = t.to_lowercase();
                        t.contains("full") || t.contains("dialog") || t.contains("dialogue")
                    })
                    .unwrap_or(false)
            })
            .or_else(|| {
                // Avoid tracks that are clearly signs-only
                text_subs.iter().find(|s| {
                    s.tags
                        .get("title")
                        .map(|t| {
                            let t = t.to_lowercase();
                            !t.contains("sign") && !t.contains("song") && !t.contains("forced")
                        })
                        .unwrap_or(true) // no title = probably the main track
                })
            })
            .unwrap_or(&text_subs[0])
    } else {
        text_subs.first().copied().unwrap_or_else(|| &matching[0]) // fallback to bitmap if no text subs
    };

    let chosen = if !text_subs.is_empty() {
        best_text
    } else {
        &matching[0]
    };
    Some((chosen.index, chosen.codec_name.clone().unwrap_or_default()))
}

/// Compute the subtitle-stream-relative index (for `-vf subtitles=si=N`)
fn subtitle_relative_index(streams: &[ProbeStream], abs_index: usize) -> usize {
    streams
        .iter()
        .filter(|s| s.codec_type == "subtitle" && s.index < abs_index)
        .count()
}

/// #73: pick the stream offset. The ad-hoc queue is VOD: an explicit,
/// finite, non-negative `start` wins, clamped just under the media's end so
/// a seek-to-end still opens a session (which then `ended`s immediately).
/// Everything else — broadcast channels, absent/garbage starts — uses the
/// wall-clock offset.
fn vod_offset(is_queue: bool, start: Option<f64>, wall: f64, duration: f64) -> f64 {
    match start {
        Some(s) if is_queue && s.is_finite() && s >= 0.0 => {
            if duration > 0.1 {
                s.min((duration - 0.1).max(0.0))
            } else {
                s
            }
        }
        _ => wall,
    }
}

/// Returns true if the codec is a bitmap subtitle format
fn is_bitmap_subtitle(codec: &str) -> bool {
    matches!(codec, "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvbsub")
}

/// The `-vf` chain for a transcode. None when a complex filtergraph already
/// feeds the video stream and has every filter in it: ffmpeg refuses both
/// kinds for one stream (#344).
fn simple_video_filters(uses_filter_complex: bool, parts: Vec<String>) -> Option<String> {
    (!uses_filter_complex && !parts.is_empty()).then(|| parts.join(","))
}

/// Parse a resolution string like "720p" or "480p" into a pixel height.
/// Returns None for unrecognized formats (no scaling applied).
fn parse_resolution(res: &str) -> Option<u32> {
    let s = res.trim().to_lowercase();
    let s = s.strip_suffix('p').unwrap_or(&s);
    s.parse::<u32>().ok().filter(|h| (240..=2160).contains(h))
}

/// Resolve the block covering `now` for a channel: the queue plays its head;
/// configured channels come from the shared schedule cache (exact at
/// transitions), falling back to the executor's playback state.
async fn resolve_current_block(
    state: &AppState,
    channel_id: &str,
    session: Option<&str>,
    now: chrono::DateTime<Utc>,
) -> Option<crate::schedule_engine::generator::ScheduleBlock> {
    if channel_id == crate::shared_state::QUEUE_CHANNEL_ID {
        let queue = crate::web::sessions::queue_for(state, session).await?;
        let block = queue.read().await.current_block();
        return block;
    }
    let cached = state
        .schedule_cache
        .read()
        .await
        .get(channel_id)
        .and_then(|(_, blocks)| {
            blocks
                .iter()
                .find(|b| b.start_time <= now && now < b.end_time)
                .cloned()
        });
    match cached {
        Some(b) => Some(b),
        None => state
            .get_playback_state(channel_id)
            .await
            .and_then(|ps| ps.current_block),
    }
}

// ── Track listing ───────────────────────────────────────────────────────────

/// One selectable track of the currently playing media
#[derive(serde::Serialize)]
pub struct TrackInfo {
    /// Absolute stream index — pass as ?audio= / ?sub= on the stream URL
    pub index: usize,
    pub codec: String,
    pub language: String,
    pub title: String,
    /// Whether the default selection logic would pick this track
    pub selected: bool,
}

#[derive(serde::Serialize)]
pub struct TracksResponse {
    pub media_title: String,
    pub audio: Vec<TrackInfo>,
    pub subtitles: Vec<TrackInfo>,
}

/// GET /api/stream/:channel_id/tracks — audio/subtitle tracks of the media
/// playing NOW on a channel (or the queue head), with the default selection
/// marked. Feeds the player's track dropdowns.
pub async fn stream_tracks(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
    Query(which): Query<crate::web::queue::SessionParam>,
) -> Result<axum::Json<TracksResponse>, StatusCode> {
    let now = Utc::now();
    let block = resolve_current_block(&state, &channel_id, which.session.as_deref(), now)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let streams = probe_streams(&block.primary_media.path).await;

    // What the default logic would pick for this channel
    let channel_config = state.config.get_channel(&channel_id);
    let (audio_language, subtitle_language) = if channel_id == crate::shared_state::QUEUE_CHANNEL_ID
    {
        (
            state.config.app.queue_audio_language.clone(),
            state.config.app.queue_subtitle_language.clone(),
        )
    } else {
        (
            channel_config.and_then(|c| c.audio_language.clone()),
            channel_config.and_then(|c| c.subtitle_language.clone()),
        )
    };
    let default_audio = audio_language
        .as_deref()
        .and_then(|lang| find_audio_stream(&streams, lang))
        .or_else(|| {
            streams
                .iter()
                .find(|s| s.codec_type == "audio")
                .map(|s| s.index)
        });
    let default_sub = subtitle_language
        .as_deref()
        .and_then(|lang| find_subtitle_stream(&streams, lang))
        .map(|(idx, _)| idx);

    let to_info = |s: &ProbeStream, selected: bool| TrackInfo {
        index: s.index,
        codec: s.codec_name.clone().unwrap_or_default(),
        language: s.tags.get("language").cloned().unwrap_or_default(),
        title: s.tags.get("title").cloned().unwrap_or_default(),
        selected,
    };
    let audio = streams
        .iter()
        .filter(|s| s.codec_type == "audio")
        .map(|s| to_info(s, Some(s.index) == default_audio))
        .collect();
    let subtitles = streams
        .iter()
        .filter(|s| s.codec_type == "subtitle")
        .map(|s| to_info(s, Some(s.index) == default_sub))
        .collect();

    Ok(axum::Json(TracksResponse {
        media_title: block.primary_media.display_name(),
        audio,
        subtitles,
    }))
}

// ── Stream endpoint ─────────────────────────────────────────────────────────

/// Stream media file for a channel via ffmpeg.
///
/// Probes the source to decide between transmux (`-c copy`, fast) and
/// transcode (re-encode incompatible codecs for browser playback).
/// Seeks to the executor's current offset via `-ss`.
///
/// When a channel has `audio_language` configured, the matching audio track
/// is selected. When `subtitle_language` is set, subtitles are burned into
/// the video (forces transcode).
pub async fn stream_channel(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
    Query(params): Query<StreamParams>,
) -> Result<Response, StatusCode> {
    // #119: a web bundle from another build opens no session here. Its page
    // shows a refresh notice; a runaway one is turned away before any ffmpeg
    // starts.
    if stale_bundle(params.b.as_deref(), crate::BUILD_VERSION) {
        return Err(StatusCode::CONFLICT);
    }

    // Resolve the current block: the reserved "queue" channel plays the
    // ad-hoc playlist head; everything else resolves the block covering NOW
    // from the shared schedule cache. (The executor's playback_state lags a
    // beat at block transitions — its wakeup vs. the client's immediate
    // reload after `ended` — which returned dead blocks and flashed
    // "please stand by" between programs. The cache is always exact.)
    let now = Utc::now();
    let block = resolve_current_block(&state, &channel_id, params.session.as_deref(), now)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;

    // Audio/subtitle preferences: channel config, or the app-level queue
    // defaults for the ad-hoc queue (it has no channel entry).
    let channel_config = state.config.get_channel(&channel_id);
    let (audio_language, subtitle_language) = if channel_id == crate::shared_state::QUEUE_CHANNEL_ID
    {
        (
            state.config.app.queue_audio_language.clone(),
            state.config.app.queue_subtitle_language.clone(),
        )
    } else {
        (
            channel_config.and_then(|c| c.audio_language.clone()),
            channel_config.and_then(|c| c.subtitle_language.clone()),
        )
    };
    // Resolution: channel config sets the max, client can request equal or lower
    let channel_max_height = channel_config
        .and_then(|c| c.transcode_resolution.as_deref())
        .and_then(parse_resolution);
    let client_height = params.res.as_deref().and_then(parse_resolution);
    let max_height = match (channel_max_height, client_height) {
        (Some(ch), Some(cl)) => Some(ch.min(cl)), // client can't exceed channel max
        (Some(ch), None) => Some(ch),
        (None, Some(cl)) => Some(cl),
        (None, None) => None,
    };

    let file_path = &block.primary_media.path;

    // Verify file exists
    if !file_path.exists() {
        return Err(StatusCode::NOT_FOUND);
    }

    // Calculate offset into the current block with subsecond precision
    let now = Utc::now();
    let offset_ms = now
        .signed_duration_since(block.start_time)
        .num_milliseconds()
        .max(0);
    let media_duration_ms = block.primary_media.duration.num_milliseconds();
    let media_duration = media_duration_ms as f64 / 1000.0;
    // #73: the queue is VOD — an explicit ?start=T wins over the engine
    // clock (each seek is a fresh session from T). Broadcast channels
    // always derive from wall time; a stray ?start cannot desync them.
    let is_queue = channel_id == crate::shared_state::QUEUE_CHANNEL_ID;
    let offset_secs = vod_offset(
        is_queue,
        params.start,
        offset_ms as f64 / 1000.0,
        media_duration,
    );

    // If the media has already finished within this block, nothing to stream
    if media_duration > 0.1 && offset_secs >= media_duration {
        info!(
            "Media '{}' ended ({:.0}s into {:.0}s block, media is {:.0}s), returning 204",
            block.primary_media.display_name(),
            offset_secs,
            (block.end_time - block.start_time).num_seconds(),
            media_duration,
        );
        return Ok(Response::builder()
            .status(StatusCode::NO_CONTENT)
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::empty())
            .unwrap());
    }

    let offset = offset_secs;

    // ── Probe source and determine what needs transcoding ────────────────

    let force_transcode = params.transcode.as_deref() == Some("force");
    let streams = probe_streams(file_path).await;

    let (needs_video_transcode, needs_audio_transcode) = if force_transcode {
        (true, true)
    } else {
        analyze_transcode_needs(&streams)
    };

    // Resolve audio track (use language preference or fall back to first)
    let mut audio_stream_index = audio_language
        .as_deref()
        .and_then(|lang| find_audio_stream(&streams, lang));

    // Per-request override from the player's track dropdown (validated
    // against the probed streams; invalid indices keep the default)
    if let Some(idx) = params.audio {
        if streams
            .iter()
            .any(|s| s.index == idx && s.codec_type == "audio")
        {
            audio_stream_index = Some(idx);
        }
    }

    // If we selected a non-default audio track, check if *that* track needs
    // transcode — by codec AND channel count (#93). A file's first track may
    // be a safe stereo AAC while the language-matched track is 5.1: the
    // decision must follow the track we actually map.
    let needs_audio_transcode = if let Some(idx) = audio_stream_index {
        streams
            .iter()
            .find(|s| s.index == idx)
            .map(|s| {
                let codec = s.codec_name.as_deref().unwrap_or("");
                !matches!(codec, "aac") || s.channels.unwrap_or(0) > 2
            })
            .unwrap_or(needs_audio_transcode)
    } else {
        needs_audio_transcode
    };

    // #105: queue sessions ALWAYS transcode. The VOD path feeds MSE, and
    // copy-mode remuxes of raw rips carry whatever mux quirks they came
    // with — Firefox's demuxer rejects several such shapes SILENTLY
    // (stalls, no error event; four field rounds of mid-movie freezes).
    // Freshly encoded fMP4 is the one shape weeks of playback has proven
    // on every client. Broadcast channels keep copy — their direct
    // <video> playback tolerates rips fine.
    let (needs_video_transcode, needs_audio_transcode) =
        if channel_id == crate::shared_state::QUEUE_CHANNEL_ID {
            (true, true)
        } else {
            (needs_video_transcode, needs_audio_transcode)
        };
    let mut needs_video_transcode = needs_video_transcode;

    // Resolve subtitle track
    let mut subtitle_info = subtitle_language
        .as_deref()
        .and_then(|lang| find_subtitle_stream(&streams, lang));

    // Per-request override: "none" disables burn-in; an absolute stream
    // index selects that subtitle track (validated; invalid keeps default)
    match params.sub.as_deref() {
        Some("none") => subtitle_info = None,
        Some(v) => {
            if let Some(t) = v.parse::<usize>().ok().and_then(|idx| {
                streams
                    .iter()
                    .find(|s| s.index == idx && s.codec_type == "subtitle")
                    .map(|s| (idx, s.codec_name.clone().unwrap_or_default()))
            }) {
                subtitle_info = Some(t);
            }
        }
        None => {}
    }

    // Burning subtitles requires video transcoding
    if subtitle_info.is_some() {
        needs_video_transcode = true;
    }

    // #131: an HDR source is tone-mapped to SDR, which also means a
    // transcode. Without the filters for it, the stream goes out as before.
    let hdr_source = is_hdr(&streams);
    let hdr = if hdr_source && tonemap_available().await {
        let source_height = streams
            .iter()
            .find(|s| s.codec_type == "video")
            .and_then(|s| s.height);
        Some(hdr_plan(source_height, max_height))
    } else {
        None
    };
    if hdr.is_some() {
        needs_video_transcode = true;
    }

    // Detect VAAPI early so we can log it
    let vaapi_available =
        needs_video_transcode && std::path::Path::new(crate::web::capacity::VAAPI_DEVICE).exists();

    // ── Build ffmpeg command ─────────────────────────────────────────────

    let offset_str = format!("{:.3}", offset);
    let file_str = file_path.to_string_lossy();

    // Audio map: use matched track or default to first
    let audio_map = audio_stream_index
        .map(|idx| format!("0:{}", idx))
        .unwrap_or_else(|| "0:a:0".to_string());

    // Build subtitle filter string (must outlive args)
    // Subtitle burn-in strategy:
    //
    // Text subs (ASS/SRT): use `-vf subtitles=path:si=N` for full ASS
    // rendering with embedded fonts, styling, and positioning. The subtitles=
    // filter opens the file independently via libass. To avoid path escaping
    // nightmares (apostrophes, brackets, spaces, colons — all common in
    // anime filenames), we create a temp symlink with a clean name and point
    // the filter at that instead.
    //
    // Bitmap subs (PGS/VobSub): use `-filter_complex [0:v:0][0:N]overlay`.

    #[derive(Debug)]
    enum SubStrategy {
        /// -vf subtitles=symlink:si=N (full ASS rendering via temp symlink)
        TextFilter(String),
        /// -filter_complex [0:v:0][0:N]overlay[vout] (bitmap subs)
        OverlayComplex(String),
    }

    // Create symlink for subtitle filter if needed (cleaned up after ffmpeg exits)
    let sub_symlink: Option<std::path::PathBuf> = subtitle_info.as_ref().and_then(|(_, codec)| {
        if is_bitmap_subtitle(codec) {
            None
        } else {
            let link_path = std::env::temp_dir().join(format!(
                "whatson-sub-{}-{}-{}.mkv",
                channel_id,
                std::process::id(),
                Utc::now().timestamp_millis()
            ));
            // Windows has no user-level symlinks; the Err arm falls back to
            // the overlay strategy exactly as a failed symlink does.
            #[cfg(unix)]
            let created = std::os::unix::fs::symlink(file_path, &link_path);
            #[cfg(not(unix))]
            let created: std::io::Result<()> = Err(std::io::Error::other(
                "symlink unsupported on this platform",
            ));
            match created {
                Ok(_) => Some(link_path),
                Err(e) => {
                    warn!("Failed to create subtitle symlink: {}", e);
                    None
                }
            }
        }
    });

    let sub_strategy = subtitle_info.as_ref().map(|(abs_idx, codec)| {
        if is_bitmap_subtitle(codec) {
            SubStrategy::OverlayComplex(format!("[0:v:0][0:{}]overlay[vout]", abs_idx))
        } else if let Some(ref link) = sub_symlink {
            let si = subtitle_relative_index(&streams, *abs_idx);
            SubStrategy::TextFilter(format!("subtitles={}:si={}", link.to_string_lossy(), si))
        } else {
            // Symlink failed — fall back to overlay (basic rendering)
            SubStrategy::OverlayComplex(format!("[0:v:0][0:{}]overlay[vout]", abs_idx))
        }
    });

    let uses_filter_complex = matches!(&sub_strategy, Some(SubStrategy::OverlayComplex(_)));

    // Fast input seeking: -ss before -i skips directly to the offset.
    // The subtitles= filter opens the file via symlink independently and
    // libass handles its own seeking to match the video PTS — no -copyts
    // or -start_at_zero needed.

    // #122: subtitle burn-in over VAAPI (mesa/radeonsi VCN + the overlay
    // filter, often with a 10-bit decode) sporadically SIGSEGVs ffmpeg — the
    // grey/spinner class on subtitled channels. Route sub-burn to CPU libx264
    // (stable with the overlay) and keep the scarce VAAPI slots for
    // non-subtitle transcodes. The CPU branch below applies the same subtitle
    // filter, so subtitles are preserved.
    let has_subs = subtitle_info.is_some();

    // #121: viewers of one channel watch one program at one moment, so one
    // encode can feed them all. The key names everything that changes the
    // encoded bytes; a viewer with other tracks, subtitles or height gets
    // an encode of its own. The queue is not shared: its playhead belongs
    // to each client.
    let share_key =
        (crate::core::config::TranscodeSettings::shares(state.config.app.transcode.as_ref())
            && !is_queue
            && needs_video_transcode
            && params.format.as_deref().unwrap_or("mp4") == "mp4")
            .then(|| {
                format!(
                    "{}|{}|audio={}|subs={:?}|height={:?}|hdr={}",
                    channel_id,
                    file_path.display(),
                    audio_map,
                    subtitle_info,
                    max_height,
                    hdr.is_some()
                )
            });
    if let Some(hub) = share_key
        .as_deref()
        .and_then(|key| state.shared_encodes.find(key))
    {
        info!(
            "Streaming '{}' for channel '{}': joins a shared encode with {} viewer(s)",
            block.primary_media.display_name(),
            channel_id,
            hub.viewers()
        );
        if let Some(link) = sub_symlink {
            let _ = tokio::fs::remove_file(&link).await;
        }
        return Ok(shared_response(&state, &params, &hub));
    }

    // Try to acquire a VAAPI slot; fall back to CPU if all slots are in use.
    // The permits are held until the ffmpeg process exits (moved into the reaper task).
    let vaapi_permit = if vaapi_available && !has_subs {
        state.transcode.try_hardware()
    } else {
        None
    };
    let use_vaapi = vaapi_permit.is_some();

    // Acquire CPU transcode slot when not using VAAPI (or not transcoding).
    // Copy-mode streams don't need a slot. Returns 503 if overloaded.
    let cpu_permit = if needs_video_transcode && !use_vaapi {
        match state.transcode.try_software() {
            Some(permit) => Some(permit),
            None => {
                warn!(
                    "All transcode slots full for channel '{}', returning 503",
                    channel_id
                );
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
        }
    } else {
        None
    };

    let video_mode = if !needs_video_transcode {
        "copy"
    } else if use_vaapi {
        "vaapi"
    } else {
        "cpu"
    };
    let audio_mode = if needs_audio_transcode {
        "transcode"
    } else {
        "copy"
    };
    let sub_mode = match &subtitle_info {
        Some((_, codec)) => codec.as_str(),
        None => "none",
    };

    let res_mode = max_height
        .map(|h| format!("{}p", h))
        .unwrap_or_else(|| "native".into());
    let hdr_mode = match (&hdr, hdr_source) {
        (Some(_), _) => "tone-mapped",
        (None, true) => "untouched",
        (None, false) => "no",
    };
    info!(
        "Streaming '{}' for channel '{}': offset={:.1}s, duration={:.0}s, video={}, audio={}, subs={}, res={}, hdr={}",
        block.primary_media.display_name(),
        channel_id,
        offset,
        media_duration,
        video_mode,
        audio_mode,
        sub_mode,
        res_mode,
        hdr_mode,
    );

    let mut args: Vec<String> = vec!["-nostdin".into(), "-loglevel".into(), "error".into()];

    // Initialize VAAPI device before input when hardware encoding
    if use_vaapi {
        args.extend_from_slice(&[
            "-vaapi_device".into(),
            crate::web::capacity::VAAPI_DEVICE.into(),
        ]);
    }

    // Always use fast input seeking (-ss before -i) for instant startup.
    // When subs are active, we fix the timestamp mismatch using setpts in
    // the filter chain (see below).
    //
    // PACE the stream near realtime (broadcast semantics): unpaced, ffmpeg
    // blasts the file at encode speed (measured 9-10x realtime), the browser
    // hits its buffering limit and CLOSES the connection intending to resume
    // via a Range request later — but a live transcode can't resume by byte
    // offset, so the retry landed at the current wall position and the
    // element choked on the discontinuity (grey frame → standby → retry,
    // re-muting audio each cycle). A 10 s initial burst keeps startup
    // instant; a slight 1.1x steady-state keeps a modest cushion WITHOUT
    // growing the client buffer into Firefox's close threshold. #126: 1.5x
    // grew the buffer ~0.5 s per playback-second and hit that limit every
    // few minutes → close → resume-at-wall → grey flash (the residual
    // channel greys after the crash class was fixed). 1.1x grows ~0.1 s/s,
    // ~5x rarer, and the transcode's ~4x headroom still holds the cushion.
    // #73: queue streams are VOD — no realtime pacing. The pacing exists to
    // keep BROADCAST streams honest (stop the buffer-close-resume cycle);
    // a VOD client is supposed to buffer ahead, fire `ended` naturally, and
    // seek by opening a fresh session at ?start.
    if !is_queue {
        // #121: no single viewer's buffer paces a shared encode, so it
        // reads at realtime after its opening burst.
        let rate = if share_key.is_some() { "1.0" } else { "1.1" };
        args.extend_from_slice(&[
            "-readrate".into(),
            rate.into(),
            "-readrate_initial_burst".into(),
            "10".into(),
        ]);
    }
    args.extend_from_slice(&[
        "-ss".into(),
        offset_str.clone(),
        "-i".into(),
        file_str.to_string(),
    ]);

    // Scale filter: scale=-2:H keeps aspect ratio (width divisible by 2).
    // An HDR plan scales by itself, before it tone-maps.
    let scale_filter = match hdr {
        Some(_) => None,
        None => max_height.map(|h| format!("scale=-2:{}", h)),
    };

    if uses_filter_complex {
        // Bitmap subs or unsafe-path text subs: filter_complex with overlay
        if let Some(SubStrategy::OverlayComplex(ref filter)) = sub_strategy {
            let filter = &match hdr {
                Some(ref plan) => hdr_overlay(filter, plan),
                None => filter.clone(),
            };
            // With VAAPI: overlay -> [scale] -> format nv12 -> hwupload -> [vout]
            let scale_part = scale_filter
                .as_deref()
                .map(|s| format!(",{}", s))
                .unwrap_or_default();
            let filter_str = if use_vaapi {
                filter.replace(
                    "[vout]",
                    &format!("{},format=nv12,hwupload[vout]", scale_part),
                )
            } else if scale_filter.is_some() {
                filter.replace("[vout]", &format!("{}[vout]", scale_part))
            } else {
                filter.clone()
            };
            args.extend_from_slice(&[
                "-filter_complex".into(),
                filter_str,
                "-map".into(),
                "[vout]".into(),
                "-map".into(),
                audio_map.clone(),
            ]);
        }
    } else {
        // Text subs via -vf or no subs: standard stream maps
        args.extend_from_slice(&[
            "-map".into(),
            "0:v:0".into(),
            "-map".into(),
            audio_map.clone(),
        ]);
    }

    // Video codec
    // When using input seeking (-ss before -i) with subtitle burn-in, the
    // video PTS resets to ~0 but the subtitles= filter reads the file
    // independently and expects original timestamps. Fix: shift PTS up by
    // the seek offset before the subtitle filter, then shift back down after.
    // This gives libass the correct timestamps to match subtitle events.
    let text_subs = matches!(&sub_strategy, Some(SubStrategy::TextFilter(_)));
    let setpts_pre = if text_subs {
        Some(format!("setpts=PTS+{}/TB", offset_str))
    } else {
        None
    };
    let setpts_post = if text_subs {
        Some(format!("setpts=PTS-{}/TB", offset_str))
    } else {
        None
    };

    if needs_video_transcode {
        if use_vaapi {
            // VAAPI hardware encoding: GPU-accelerated H.264 encode.
            // Filter chain: [setpts+] -> [subs] -> [setpts-] -> [scale] -> nv12 -> hwupload
            let vf_parts: Vec<String> = {
                let mut parts = Vec::new();
                if let (Some(plan), false) = (&hdr, uses_filter_complex) {
                    parts.push(plan.filters.clone());
                }
                if let Some(ref pre) = setpts_pre {
                    parts.push(pre.clone());
                }
                if let Some(SubStrategy::TextFilter(ref filter)) = sub_strategy {
                    parts.push(filter.clone());
                }
                if let Some(ref post) = setpts_post {
                    parts.push(post.clone());
                }
                if let Some(ref sf) = scale_filter {
                    parts.push(sf.clone());
                }
                parts.push("format=nv12".into());
                parts.push("hwupload".into());
                parts
            };
            if let Some(chain) = simple_video_filters(uses_filter_complex, vf_parts) {
                args.extend_from_slice(&["-vf".into(), chain]);
            }
            if is_queue {
                // #105: queue sessions must OUTRUN realtime sustainably —
                // CQP spiked past what VAAPI encodes at >1x on complex
                // 1080p stretches, draining the client buffer (field:
                // brief mid-movie freezes, self-healed). VBR with a cap
                // keeps encode speed and the client's quota maths bounded.
                args.extend_from_slice(&[
                    "-c:v".into(),
                    "h264_vaapi".into(),
                    "-b:v".into(),
                    "6M".into(),
                    "-maxrate".into(),
                    "8M".into(),
                ]);
            } else {
                args.extend_from_slice(&[
                    "-c:v".into(),
                    "h264_vaapi".into(),
                    "-qp".into(),
                    "24".into(),
                ]);
            }
        } else {
            // CPU fallback: libx264 software encoding
            // Limit threads to avoid a single transcode consuming all cores
            args.extend_from_slice(&[
                "-c:v".into(),
                "libx264".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-preset".into(),
                "veryfast".into(),
                "-crf".into(),
                "22".into(),
                "-threads".into(),
                "4".into(),
            ]);
            if is_queue {
                // #105: capped-CRF for queue CPU fallback (same rationale
                // as the VAAPI cap above)
                args.extend_from_slice(&[
                    "-maxrate".into(),
                    "8M".into(),
                    "-bufsize".into(),
                    "16M".into(),
                ]);
            }

            // Build -vf chain: [hdr] -> [setpts+] -> [subs] -> [setpts-] -> [scale]
            let mut vf_parts: Vec<String> = Vec::new();
            if let (Some(plan), false) = (&hdr, uses_filter_complex) {
                vf_parts.push(plan.filters.clone());
            }
            if let Some(ref pre) = setpts_pre {
                vf_parts.push(pre.clone());
            }
            if let Some(SubStrategy::TextFilter(ref filter)) = sub_strategy {
                vf_parts.push(filter.clone());
            }
            if let Some(ref post) = setpts_post {
                vf_parts.push(post.clone());
            }
            if let Some(ref sf) = scale_filter {
                vf_parts.push(sf.clone());
            }
            if let Some(chain) = simple_video_filters(uses_filter_complex, vf_parts) {
                args.extend_from_slice(&["-vf".into(), chain]);
            }
        }
    } else {
        args.extend_from_slice(&["-c:v".into(), "copy".into()]);
    }

    // #121: a key frame every few seconds starts a fragment each time, and
    // a viewer can join a shared encode at any fragment.
    if share_key.is_some() {
        args.extend_from_slice(&[
            "-force_key_frames".into(),
            format!(
                "expr:gte(t,n_forced*{})",
                crate::web::shared_encode::KEY_FRAME_SECONDS
            ),
        ]);
    }

    // Audio codec
    if needs_audio_transcode {
        // #93: force stereo. Browser MSE reliably decodes stereo AAC;
        // multichannel (esp. a 5.1(side) source, which encodes to AAC with
        // channel_layout=unknown) fails the audio-config init and the whole
        // element stalls on a grey frame. -ac 2 is a no-op on mono/stereo.
        args.extend_from_slice(&[
            "-c:a".into(),
            "aac".into(),
            "-ac".into(),
            "2".into(),
            "-b:a".into(),
            "192k".into(),
        ]);
    } else {
        args.extend_from_slice(&["-c:a".into(), "copy".into()]);
    }

    let output_format = params.format.as_deref().unwrap_or("mp4");
    match output_format {
        "webm" => {
            // WebM: Firefox-native streaming format (VP8 + Vorbis)
            // Must transcode — override codec args
            args.retain(|a| {
                !matches!(
                    a.as_str(),
                    "-c:v"
                        | "-c:a"
                        | "copy"
                        | "libx264"
                        | "aac"
                        | "h264_vaapi"
                        | "-qp"
                        | "24"
                        | "-pix_fmt"
                        | "yuv420p"
                        | "-preset"
                        | "veryfast"
                        | "-crf"
                        | "22"
                        | "-b:a"
                        | "192k"
                )
            });
            args.extend_from_slice(&[
                "-c:v".into(),
                "libvpx".into(),
                "-crf".into(),
                "30".into(),
                "-b:v".into(),
                "2M".into(),
                "-c:a".into(),
                "libvorbis".into(),
                "-b:a".into(),
                "128k".into(),
                "-f".into(),
                "webm".into(),
                "pipe:1".into(),
            ]);
        }
        "ts" => {
            args.extend_from_slice(&[
                "-avoid_negative_ts".into(),
                "make_zero".into(),
                "-f".into(),
                "mpegts".into(),
                "pipe:1".into(),
            ]);
        }
        _ => {
            args.extend_from_slice(&[
                "-avoid_negative_ts".into(),
                "make_zero".into(),
                "-movflags".into(),
                "frag_keyframe+empty_moov+default_base_moof".into(),
                "-frag_duration".into(),
                MAX_FRAGMENT_MICROS.into(),
                "-f".into(),
                "mp4".into(),
                "pipe:1".into(),
            ]);
        }
    }

    let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    tracing::debug!("ffmpeg args [{}]: {:?}", channel_id, args_ref);

    let mut child = Command::new("ffmpeg")
        .args(&args_ref)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            warn!("Failed to spawn ffmpeg: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    // Log ffmpeg stderr in background for diagnostics
    if let Some(stderr) = child.stderr.take() {
        let ch_id = channel_id.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut buf = String::new();
            let mut reader = tokio::io::BufReader::new(stderr);
            if reader.read_to_string(&mut buf).await.is_ok() && !buf.is_empty() {
                let trimmed = buf.trim();
                if trimmed.contains("Broken pipe") && !trimmed.contains("Error opening") {
                    tracing::debug!("ffmpeg pipe closed [{}] (client disconnected)", ch_id);
                } else {
                    warn!("ffmpeg stderr [{}]: {}", ch_id, trimmed);
                }
            }
        });
    }

    // #121: a shared encode belongs to its hub, which keeps the encoder
    // slots and the subtitle link until ffmpeg ends, and stops ffmpeg once
    // nobody reads from it.
    if let Some(key) = share_key {
        let held = (vaapi_permit, cpu_permit, RemoveOnDrop(sub_symlink.clone()));
        let hub = state
            .shared_encodes
            .start(key, child, held)
            .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
        return Ok(shared_response(&state, &params, &hub));
    }

    let stdout = child
        .stdout
        .take()
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;

    // Count this as an active client stream for the duration of the ffmpeg
    // process — deploy tooling reads this to avoid restarting mid-stream.
    // A viewer that holds a fresh viewing lease is counted by the lease
    // (#113), as tagged raw requests are (#186).
    let leased = params
        .viewing
        .as_deref()
        .is_some_and(|uid| state.has_viewing_lease(uid));
    let stream_guard =
        (!leased).then(|| crate::shared_state::StreamGuard::new(state.active_streams.clone()));

    // Reap the ffmpeg child process, release VAAPI slot, and clean up symlink.
    // For the queue channel, also watchdog the playlist head: when the viewer
    // skips/removes the playing item, the old ffmpeg would happily pipe the
    // rest of the file — kill it so the client's stream ends and its reload
    // picks up the new head.
    let child_pid = child.id();
    let cleanup_symlink = sub_symlink.clone();
    let watchdog_state = if channel_id == crate::shared_state::QUEUE_CHANNEL_ID {
        crate::web::sessions::queue_for(&state, params.session.as_deref())
            .await
            .map(|queue| (queue, block.primary_media.path.clone()))
    } else {
        None
    };
    tokio::spawn(async move {
        if let Some((watched_queue, streamed_path)) = watchdog_state {
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(1));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    status = child.wait() => {
                        match status {
                            Ok(s) => tracing::debug!("ffmpeg pid {} exited: {}", child_pid.unwrap_or(0), s),
                            Err(e) => tracing::warn!("ffmpeg wait error: {}", e),
                        }
                        break;
                    }
                    _ = ticker.tick() => {
                        let head = watched_queue.read().await.current_block();
                        let superseded = match head {
                            Some(b) => b.primary_media.path != streamed_path,
                            None => true, // queue emptied
                        };
                        if superseded {
                            tracing::info!("queue head changed — stopping superseded stream");
                            let _ = child.start_kill();
                            let _ = child.wait().await;
                            break;
                        }
                    }
                }
            }
        } else {
            match child.wait().await {
                Ok(s) => tracing::debug!("ffmpeg pid {} exited: {}", child_pid.unwrap_or(0), s),
                Err(e) => tracing::warn!("ffmpeg wait error: {}", e),
            }
        }
        // Release semaphore permits (drop returns them to the pool)
        drop(vaapi_permit);
        drop(cpu_permit);
        // Decrement the active-stream count now the pipe is closed
        drop(stream_guard);
        // Clean up temp symlink
        if let Some(link) = cleanup_symlink {
            let _ = tokio::fs::remove_file(&link).await;
        }
    });

    let stream = ReaderStream::new(stdout);

    let content_type = match output_format {
        "webm" => "video/webm",
        "ts" => "video/mp2t",
        _ => "video/mp4",
    };

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(stream))
        .unwrap())
}

// ── Direct Play (raw file) ────────────────────────────────────────────────

/// Wraps a byte stream so an active-stream guard is held for the stream's whole
/// lifetime — dropped only when the response body finishes or is dropped. This
/// lets the deploy viewer-guard count Direct Play clients while bytes are in
/// flight, the same way a transcode session does.
struct GuardedStream<S> {
    inner: S,
    _guard: Option<crate::shared_state::StreamGuard>,
}

impl<S: futures::Stream + Unpin> futures::Stream for GuardedStream<S> {
    type Item = S::Item;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        std::pin::Pin::new(&mut self.inner).poll_next(cx)
    }
}

/// GET /api/raw/:channel_id — Direct Play. Serves the ORIGINAL file bytes of the
/// current block (or the queue head) with HTTP range support and no transcode:
/// the native client's player opens this URL and decodes it locally, seeking by
/// byte range. Channels and the queue resolve through the same current-block
/// logic as `/api/stream`, so the client never needs a filesystem path.
pub async fn serve_raw(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
    Query(which): Query<crate::web::queue::SessionParam>,
    headers: axum::http::HeaderMap,
) -> Result<Response, StatusCode> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};

    let now = Utc::now();
    let block = resolve_current_block(&state, &channel_id, which.session.as_deref(), now)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    let path = block.primary_media.path.clone();

    let mut file = tokio::fs::File::open(&path)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let size = file
        .metadata()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .len();
    let content_type = mime_from_path(&path);

    // Held for the whole response body (via GuardedStream) so untagged
    // consumers (curl, a bare mpv) register while bytes are moving. Native
    // clients tag requests with their viewing-lease uid (#186) and are
    // counted by the lease instead — guarding them here would double-count.
    let guard = (!headers.contains_key("x-whatson-viewing"))
        .then(|| crate::shared_state::StreamGuard::new(state.active_streams.clone()));

    let requested = headers
        .get(axum::http::header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|r| parse_range(r, size));

    if let Some((start, end)) = requested {
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let len = end - start + 1;
        let stream = GuardedStream {
            inner: ReaderStream::new(file.take(len)),
            _guard: guard,
        };
        Ok(Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"))
            .header(header::CONTENT_LENGTH, len.to_string())
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from_stream(stream))
            .unwrap())
    } else {
        let stream = GuardedStream {
            inner: ReaderStream::new(file),
            _guard: guard,
        };
        Ok(Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, size.to_string())
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from_stream(stream))
            .unwrap())
    }
}

/// Removes a file when dropped: the subtitle link of an encode that a hub
/// owns.
struct RemoveOnDrop(Option<std::path::PathBuf>);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// #121: one viewer's response from a shared encode. The viewer counts as
/// an active stream while it reads, unless a viewing lease counts it.
fn shared_response(
    state: &AppState,
    params: &StreamParams,
    hub: &std::sync::Arc<crate::web::shared_encode::Hub>,
) -> Response {
    let leased = params
        .viewing
        .as_deref()
        .is_some_and(|uid| state.has_viewing_lease(uid));
    let guard =
        (!leased).then(|| crate::shared_state::StreamGuard::new(state.active_streams.clone()));
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(hub.subscribe(guard)))
        .unwrap()
}

/// Test signal: generates a short SMPTE color bars video to a temp file
/// and serves it with proper Content-Length. Used to diagnose whether
/// mobile browsers can play video from this server at all.
///
/// GET /test/signal — serves a 10-second H.264+AAC MP4 test pattern
pub async fn test_signal() -> Result<Response, StatusCode> {
    use tokio::fs;

    let tmp_path = std::env::temp_dir().join("whatson-test-signal.fmp4");
    let tmp_str = tmp_path.to_string_lossy().to_string();

    // Generate 10s SMPTE color bars with tone as fragmented MP4 (MSE-compatible)
    if !tmp_path.exists() {
        let status = Command::new("ffmpeg")
            .args([
                "-y",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "smptebars=duration=10:size=640x360:rate=30",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=10",
                "-c:v",
                "libx264",
                "-profile:v",
                "baseline",
                "-level",
                "3.0",
                "-pix_fmt",
                "yuv420p",
                "-preset",
                "ultrafast",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-movflags",
                "frag_keyframe+empty_moov+default_base_moof",
                "-f",
                "mp4",
                &tmp_str,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map_err(|e| {
                warn!("Failed to run ffmpeg for test signal: {}", e);
                StatusCode::INTERNAL_SERVER_ERROR
            })?;

        if !status.success() {
            warn!("ffmpeg test signal generation failed: {}", status);
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
        info!("Generated test signal at {:?}", tmp_path);
    }

    let data = fs::read(&tmp_path).await.map_err(|e| {
        warn!("Failed to read test signal file: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let len = data.len();
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::CONTENT_LENGTH, len)
        .header(header::ACCEPT_RANGES, "bytes")
        .body(Body::from(data))
        .unwrap())
}

/// Longest fragment of an mp4 stream, in microseconds (#232). Fragments are
/// cut at video key frames. With key frames more than about 87 s apart, one
/// fragment's index outgrows ffmpeg's 32 KiB output buffer, and ffmpeg
/// cannot patch box sizes on a pipe: that stream is malformed. Content with
/// key frames every few seconds never reaches this cap.
const MAX_FRAGMENT_MICROS: &str = "30000000";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stale_bundle_refuses_only_a_tag_from_another_build() {
        // #119: untagged consumers and the matching bundle are served.
        assert!(!stale_bundle(None, "v1.0.0"));
        assert!(!stale_bundle(Some("v1.0.0"), "v1.0.0"));
        assert!(stale_bundle(Some("v0.9.9"), "v1.0.0"));
        assert!(stale_bundle(Some("v1.0.0-1-gabcdef01"), "v1.0.0"));
        assert!(stale_bundle(Some(""), "v1.0.0"));
    }

    #[test]
    fn test_no_simple_filters_beside_a_complex_graph() {
        // #344
        let parts = || vec!["scale=-2:480".to_string(), "format=nv12".to_string()];
        assert_eq!(
            simple_video_filters(false, parts()).as_deref(),
            Some("scale=-2:480,format=nv12")
        );
        assert_eq!(simple_video_filters(true, parts()), None);
        assert_eq!(simple_video_filters(false, Vec::new()), None);
    }

    #[test]
    fn test_parse_range_full() {
        let result = parse_range("bytes=0-999", 1000);
        assert_eq!(result, Some((0, 999)));
    }

    #[test]
    fn test_parse_range_open_end() {
        let result = parse_range("bytes=500-", 1000);
        assert_eq!(result, Some((500, 999)));
    }

    #[test]
    fn test_parse_range_partial() {
        let result = parse_range("bytes=100-499", 1000);
        assert_eq!(result, Some((100, 499)));
    }

    #[test]
    fn test_parse_range_invalid_start_past_end() {
        let result = parse_range("bytes=1000-", 1000);
        assert_eq!(result, None);
    }

    #[test]
    fn test_parse_range_invalid_no_prefix() {
        let result = parse_range("0-999", 1000);
        assert_eq!(result, None);
    }

    #[test]
    fn test_parse_range_end_exceeds_size() {
        let result = parse_range("bytes=0-1000", 1000);
        assert_eq!(result, None);
    }

    #[test]
    fn test_mime_from_path_mp4() {
        assert_eq!(mime_from_path(FilePath::new("video.mp4")), "video/mp4");
    }

    #[test]
    fn test_mime_from_path_mkv() {
        assert_eq!(
            mime_from_path(FilePath::new("video.mkv")),
            "video/x-matroska"
        );
    }

    #[test]
    fn test_vod_offset_queue_start_honored_and_clamped() {
        // queue + valid start wins
        assert_eq!(vod_offset(true, Some(42.0), 7.0, 600.0), 42.0);
        // clamped just under duration
        assert_eq!(vod_offset(true, Some(900.0), 7.0, 600.0), 599.9);
        // seek to 0 is exact
        assert_eq!(vod_offset(true, Some(0.0), 7.0, 600.0), 0.0);
        // unknown duration: start passes through
        assert_eq!(vod_offset(true, Some(42.0), 7.0, 0.0), 42.0);
    }

    #[test]
    fn test_vod_offset_ignored_for_channels_and_garbage() {
        // broadcast channels: wall clock always
        assert_eq!(vod_offset(false, Some(42.0), 7.0, 600.0), 7.0);
        // absent / negative / non-finite: wall clock
        assert_eq!(vod_offset(true, None, 7.0, 600.0), 7.0);
        assert_eq!(vod_offset(true, Some(-3.0), 7.0, 600.0), 7.0);
        assert_eq!(vod_offset(true, Some(f64::NAN), 7.0, 600.0), 7.0);
    }

    #[test]
    fn test_mime_from_path_m4v_is_mp4() {
        assert_eq!(mime_from_path(FilePath::new("video.m4v")), "video/mp4");
    }

    #[test]
    fn test_mime_from_path_webm() {
        assert_eq!(mime_from_path(FilePath::new("video.webm")), "video/webm");
    }

    #[test]
    fn test_mime_from_path_unknown() {
        assert_eq!(
            mime_from_path(FilePath::new("file.xyz")),
            "application/octet-stream"
        );
    }

    #[test]
    fn test_mime_from_path_case_insensitive() {
        assert_eq!(mime_from_path(FilePath::new("video.MP4")), "video/mp4");
    }

    #[test]
    fn test_find_audio_stream_match() {
        let streams = vec![
            ProbeStream {
                index: 0,
                codec_type: "video".into(),
                codec_name: Some("h264".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: HashMap::new(),
            },
            ProbeStream {
                index: 1,
                codec_type: "audio".into(),
                codec_name: Some("aac".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: [("language".into(), "eng".into())].into(),
            },
            ProbeStream {
                index: 2,
                codec_type: "audio".into(),
                codec_name: Some("flac".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: [("language".into(), "jpn".into())].into(),
            },
        ];
        assert_eq!(find_audio_stream(&streams, "jpn"), Some(2));
        assert_eq!(find_audio_stream(&streams, "eng"), Some(1));
        assert_eq!(find_audio_stream(&streams, "fra"), None);
    }

    #[test]
    fn test_find_subtitle_prefers_text() {
        let streams = vec![
            ProbeStream {
                index: 2,
                codec_type: "subtitle".into(),
                codec_name: Some("ass".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: [("language".into(), "eng".into())].into(),
            },
            ProbeStream {
                index: 3,
                codec_type: "subtitle".into(),
                codec_name: Some("hdmv_pgs_subtitle".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: [("language".into(), "eng".into())].into(),
            },
        ];
        let result = find_subtitle_stream(&streams, "eng");
        assert_eq!(result, Some((2, "ass".into())));
    }

    #[test]
    fn test_find_subtitle_falls_back_to_bitmap() {
        let streams = vec![ProbeStream {
            index: 3,
            codec_type: "subtitle".into(),
            codec_name: Some("hdmv_pgs_subtitle".into()),
            pix_fmt: None,
            color_transfer: None,
            height: None,
            channels: None,
            tags: [("language".into(), "eng".into())].into(),
        }];
        let result = find_subtitle_stream(&streams, "eng");
        assert_eq!(result, Some((3, "hdmv_pgs_subtitle".into())));
    }

    #[test]
    fn test_subtitle_relative_index() {
        let streams = vec![
            ProbeStream {
                index: 0,
                codec_type: "video".into(),
                codec_name: None,
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: HashMap::new(),
            },
            ProbeStream {
                index: 1,
                codec_type: "audio".into(),
                codec_name: None,
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: HashMap::new(),
            },
            ProbeStream {
                index: 2,
                codec_type: "subtitle".into(),
                codec_name: Some("ass".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: [("language".into(), "eng".into())].into(),
            },
            ProbeStream {
                index: 3,
                codec_type: "subtitle".into(),
                codec_name: Some("ass".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: [("language".into(), "jpn".into())].into(),
            },
        ];
        assert_eq!(subtitle_relative_index(&streams, 2), 0); // first sub
        assert_eq!(subtitle_relative_index(&streams, 3), 1); // second sub
    }

    #[test]
    fn test_analyze_transcode_needs_copy() {
        let streams = vec![
            ProbeStream {
                index: 0,
                codec_type: "video".into(),
                codec_name: Some("h264".into()),
                pix_fmt: Some("yuv420p".into()),
                color_transfer: None,
                height: None,
                channels: None,
                tags: HashMap::new(),
            },
            ProbeStream {
                index: 1,
                codec_type: "audio".into(),
                codec_name: Some("aac".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: HashMap::new(),
            },
        ];
        assert_eq!(analyze_transcode_needs(&streams), (false, false));
    }

    #[test]
    fn test_analyze_transcode_needs_10bit() {
        let streams = vec![
            ProbeStream {
                index: 0,
                codec_type: "video".into(),
                codec_name: Some("h264".into()),
                pix_fmt: Some("yuv420p10le".into()),
                color_transfer: None,
                height: None,
                channels: None,
                tags: HashMap::new(),
            },
            ProbeStream {
                index: 1,
                codec_type: "audio".into(),
                codec_name: Some("flac".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: None,
                tags: HashMap::new(),
            },
        ];
        assert_eq!(analyze_transcode_needs(&streams), (true, true));
    }

    #[test]
    fn test_analyze_transcode_needs_multichannel_aac_transcodes() {
        // #93: h264 video is copy-safe, but a 5.1 AAC track must be
        // transcoded (→ downmixed to stereo) — copied multichannel AAC
        // fails MSE audio-config init (grey spinner, no video).
        let streams = vec![
            ProbeStream {
                index: 0,
                codec_type: "video".into(),
                codec_name: Some("h264".into()),
                pix_fmt: Some("yuv420p".into()),
                color_transfer: None,
                height: None,
                channels: None,
                tags: HashMap::new(),
            },
            ProbeStream {
                index: 1,
                codec_type: "audio".into(),
                codec_name: Some("aac".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: Some(6),
                tags: HashMap::new(),
            },
        ];
        assert_eq!(analyze_transcode_needs(&streams), (false, true));
    }

    #[test]
    fn test_analyze_transcode_needs_stereo_aac_copies() {
        // Stereo AAC stays copy — the downmix only triggers above 2ch.
        let streams = vec![
            ProbeStream {
                index: 0,
                codec_type: "video".into(),
                codec_name: Some("h264".into()),
                pix_fmt: Some("yuv420p".into()),
                color_transfer: None,
                height: None,
                channels: None,
                tags: HashMap::new(),
            },
            ProbeStream {
                index: 1,
                codec_type: "audio".into(),
                codec_name: Some("aac".into()),
                pix_fmt: None,
                color_transfer: None,
                height: None,
                channels: Some(2),
                tags: HashMap::new(),
            },
        ];
        assert_eq!(analyze_transcode_needs(&streams), (false, false));
    }

    fn video_stream(transfer: Option<&str>, height: Option<u32>) -> ProbeStream {
        ProbeStream {
            index: 0,
            codec_type: "video".into(),
            codec_name: Some("hevc".into()),
            pix_fmt: Some("yuv420p10le".into()),
            color_transfer: transfer.map(str::to_string),
            height,
            channels: None,
            tags: HashMap::new(),
        }
    }

    #[test]
    fn test_hdr_is_read_from_the_video_transfer() {
        // #131: PQ and HLG are HDR; 10-bit SDR and untagged video are not.
        assert!(is_hdr(&[video_stream(Some("smpte2084"), Some(2160))]));
        assert!(is_hdr(&[video_stream(Some("arib-std-b67"), Some(1080))]));
        assert!(!is_hdr(&[video_stream(Some("bt709"), Some(1080))]));
        assert!(!is_hdr(&[video_stream(None, Some(1080))]));
        assert!(!is_hdr(&[]));
    }

    #[test]
    fn test_hdr_plan_scales_before_it_tone_maps() {
        // 2160p with no requested height: capped at 1080p, scale first.
        let plan = hdr_plan(Some(2160), None);
        assert_eq!(plan.filters, format!("scale=-2:1080,{TONEMAP_CHAIN}"));
        assert_eq!(plan.shrink, Some((1080, 2160)));
        // Already small enough: tone-map only.
        let plan = hdr_plan(Some(1080), None);
        assert_eq!(plan.filters, TONEMAP_CHAIN);
        assert_eq!(plan.shrink, None);
        // A requested height below the cap wins; one above it does not.
        assert!(hdr_plan(Some(2160), Some(720))
            .filters
            .starts_with("scale=-2:720,"));
        assert!(hdr_plan(Some(2160), Some(2160))
            .filters
            .starts_with("scale=-2:1080,"));
        // Unknown source height: scale to be safe, nothing to shrink by.
        let plan = hdr_plan(None, None);
        assert!(plan.filters.starts_with("scale=-2:1080,"));
        assert_eq!(plan.shrink, None);
    }

    #[test]
    fn test_hdr_overlay_tone_maps_under_the_subtitles() {
        let overlay = "[0:v:0][0:4]overlay[vout]";
        let shrunk = hdr_overlay(overlay, &hdr_plan(Some(2160), None));
        assert_eq!(
            shrunk,
            format!(
                "[0:v:0]scale=-2:1080,{TONEMAP_CHAIN}[hdr];\
                 [0:4]scale=iw*1080/2160:ih*1080/2160[sub];[hdr][sub]overlay[vout]"
            )
        );
        let same_size = hdr_overlay(overlay, &hdr_plan(Some(1080), None));
        assert_eq!(
            same_size,
            format!("[0:v:0]{TONEMAP_CHAIN}[hdr];[hdr][0:4]overlay[vout]")
        );
    }

    #[test]
    fn test_filter_listing_needs_every_named_filter() {
        let listing = " .S tonemap           V->V       Conversion to/from different dynamic ranges.\n \
                       .. tonemap_vaapi     V->V       VAAPI VPP for tone-mapping\n \
                       .S zscale            V->V       Apply resizing, colorspace and bit depth conversion.\n";
        assert!(lists_filters(listing, &["zscale", "tonemap"]));
        assert!(!lists_filters(listing, &["zscale", "libplacebo"]));
        // A longer name that starts with the wanted one is another filter.
        assert!(!lists_filters(
            " .. tonemap_vaapi     V->V       VAAPI VPP for tone-mapping\n",
            &["tonemap"]
        ));
    }
}
