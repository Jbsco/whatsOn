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
use serde::Deserialize;
use chrono::Utc;
use std::collections::HashMap;
use std::path::Path as FilePath;
use std::process::Stdio;
use tokio::process::Command;
use tokio_util::io::ReaderStream;
use tracing::{info, warn};

use crate::web::AppState;

/// Query parameters for the stream endpoint
#[derive(Debug, Deserialize, Default)]
pub struct StreamParams {
    /// Cache-busting retry counter (from VideoPlayer)
    pub r: Option<u32>,
    /// Force full transcode (for mobile compatibility testing)
    pub transcode: Option<String>,
    /// Output format: "mp4" (default fMP4), "ts" (MPEG-TS), or "webm"
    pub format: Option<String>,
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
            "-v", "quiet",
            "-show_entries", "stream=index,codec_type,codec_name,pix_fmt:stream_tags=language,title",
            "-of", "json",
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
            let pix_fmt = s.pix_fmt.as_deref().unwrap_or("");
            pix_fmt.contains("10le") || pix_fmt.contains("10be") || pix_fmt.contains("12")
        })
        .unwrap_or(false);

    let needs_audio = streams
        .iter()
        .find(|s| s.codec_type == "audio")
        .map(|s| {
            let codec = s.codec_name.as_deref().unwrap_or("");
            !matches!(codec, "aac" | "mp3" | "opus")
        })
        .unwrap_or(true);

    (needs_video, needs_audio)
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
    let text_sub = matching.iter().find(|s| {
        matches!(
            s.codec_name.as_deref(),
            Some("ass") | Some("ssa") | Some("srt") | Some("subrip") | Some("webvtt")
        )
    });

    let chosen = text_sub.unwrap_or(&matching[0]);
    Some((
        chosen.index,
        chosen.codec_name.clone().unwrap_or_default(),
    ))
}

/// Compute the subtitle-stream-relative index (for `-vf subtitles=si=N`)
fn subtitle_relative_index(streams: &[ProbeStream], abs_index: usize) -> usize {
    streams
        .iter()
        .filter(|s| s.codec_type == "subtitle" && s.index < abs_index)
        .count()
}

/// Returns true if the codec is a bitmap subtitle format
fn is_bitmap_subtitle(codec: &str) -> bool {
    matches!(codec, "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvbsub")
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
    // Get current playback state to find the file path
    let playback = state
        .get_playback_state(&channel_id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;

    // Look up channel config for audio/subtitle preferences
    let channel_config = state.config.get_channel(&channel_id);
    let audio_language = channel_config.and_then(|c| c.audio_language.clone());
    let subtitle_language = channel_config.and_then(|c| c.subtitle_language.clone());

    let block = playback.current_block.ok_or(StatusCode::NOT_FOUND)?;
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
    let offset_secs = offset_ms as f64 / 1000.0;
    let media_duration_ms = block.primary_media.duration.num_milliseconds();
    let media_duration = media_duration_ms as f64 / 1000.0;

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

    let (mut needs_video_transcode, needs_audio_transcode) = if force_transcode {
        (true, true)
    } else {
        analyze_transcode_needs(&streams)
    };

    // Resolve audio track (use language preference or fall back to first)
    let audio_stream_index = audio_language
        .as_deref()
        .and_then(|lang| find_audio_stream(&streams, lang));

    // If we selected a non-default audio track, check if *that* track needs transcode
    let needs_audio_transcode = if let Some(idx) = audio_stream_index {
        streams
            .iter()
            .find(|s| s.index == idx)
            .map(|s| {
                let codec = s.codec_name.as_deref().unwrap_or("");
                !matches!(codec, "aac" | "mp3" | "opus")
            })
            .unwrap_or(needs_audio_transcode)
    } else {
        needs_audio_transcode
    };

    // Resolve subtitle track
    let subtitle_info = subtitle_language
        .as_deref()
        .and_then(|lang| find_subtitle_stream(&streams, lang));

    // Burning subtitles requires video transcoding
    if subtitle_info.is_some() {
        needs_video_transcode = true;
    }

    let video_mode = if needs_video_transcode { "transcode" } else { "copy" };
    let audio_mode = if needs_audio_transcode { "transcode" } else { "copy" };
    let sub_mode = match &subtitle_info {
        Some((_, codec)) => codec.as_str(),
        None => "none",
    };

    info!(
        "Streaming '{}' for channel '{}': offset={:.1}s, duration={:.0}s, video={}, audio={}, subs={}",
        block.primary_media.display_name(),
        channel_id,
        offset,
        media_duration,
        video_mode,
        audio_mode,
        sub_mode,
    );

    // ── Build ffmpeg command ─────────────────────────────────────────────

    let offset_str = format!("{:.3}", offset);
    let file_str = file_path.to_string_lossy();

    // Audio map: use matched track or default to first
    let audio_map = audio_stream_index
        .map(|idx| format!("0:{}", idx))
        .unwrap_or_else(|| "0:a:0".to_string());

    // Build subtitle filter string (must outlive args)
    let sub_filter = subtitle_info.as_ref().map(|(abs_idx, codec)| {
        if is_bitmap_subtitle(codec) {
            // Bitmap subs (PGS/VobSub): use filter_complex with overlay
            format!("[0:v:0][0:{}]overlay", abs_idx)
        } else {
            // Text subs (ASS/SRT): use subtitles filter
            let si = subtitle_relative_index(&streams, *abs_idx);
            // Escape special characters in file path for ffmpeg filter syntax
            let escaped = file_str
                .replace('\\', "\\\\\\\\")
                .replace(':', "\\\\:")
                .replace("'", "'\\''");
            format!("subtitles='{}'\\:si={}", escaped, si)
        }
    });

    let is_bitmap_sub = subtitle_info
        .as_ref()
        .map(|(_, codec)| is_bitmap_subtitle(codec))
        .unwrap_or(false);

    // Subtitle burn-in with fast seeking:
    // -ss before -i gives fast input seeking, but the subtitles filter opens
    // the file independently and matches subs by PTS. With input seeking,
    // ffmpeg resets PTS to 0 by default, causing a mismatch. Using -copyts
    // preserves original timestamps so libass renders the correct subs, then
    // -start_at_zero resets the output to start from 0.
    let burning_subs = sub_filter.is_some();

    let mut args: Vec<String> = vec![
        "-nostdin".into(),
        "-loglevel".into(), "error".into(),
        "-ss".into(), offset_str.clone(),
    ];

    if burning_subs {
        args.extend_from_slice(&["-copyts".into()]);
    }

    args.extend_from_slice(&["-i".into(), file_str.to_string()]);

    if burning_subs {
        args.extend_from_slice(&["-start_at_zero".into()]);
    }

    if let (true, Some(ref _filter)) = (is_bitmap_sub, &sub_filter) {
        // Bitmap subs: use filter_complex with overlay
        args.extend_from_slice(&[
            "-filter_complex".into(),
            format!("[0:v:0][0:{}]overlay[vout]", subtitle_info.as_ref().unwrap().0),
            "-map".into(), "[vout]".into(),
            "-map".into(), audio_map.clone(),
        ]);
    } else {
        // Normal path: explicit stream maps
        args.extend_from_slice(&[
            "-map".into(), "0:v:0".into(),
            "-map".into(), audio_map.clone(),
        ]);
    }

    // Video codec
    if needs_video_transcode {
        args.extend_from_slice(&[
            "-c:v".into(), "libx264".into(),
            "-pix_fmt".into(), "yuv420p".into(),
            "-preset".into(), "veryfast".into(),
            "-crf".into(), "22".into(),
        ]);

        // Text subtitle filter (non-bitmap): applied as -vf
        if !is_bitmap_sub {
            if let Some(ref filter) = sub_filter {
                args.extend_from_slice(&["-vf".into(), filter.clone()]);
            }
        }
    } else {
        args.extend_from_slice(&["-c:v".into(), "copy".into()]);
    }

    // Audio codec
    if needs_audio_transcode {
        args.extend_from_slice(&["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
    } else {
        args.extend_from_slice(&["-c:a".into(), "copy".into()]);
    }

    let output_format = params.format.as_deref().unwrap_or("mp4");
    match output_format {
        "webm" => {
            // WebM: Firefox-native streaming format (VP8 + Vorbis)
            // Must transcode — override codec args
            args.retain(|a| !matches!(a.as_str(), "-c:v" | "-c:a" | "copy" | "libx264" | "aac"
                | "-pix_fmt" | "yuv420p" | "-preset" | "veryfast" | "-crf" | "22"
                | "-b:a" | "192k"));
            args.extend_from_slice(&[
                "-c:v".into(), "libvpx".into(), "-crf".into(), "30".into(), "-b:v".into(), "2M".into(),
                "-c:a".into(), "libvorbis".into(), "-b:a".into(), "128k".into(),
                "-f".into(), "webm".into(),
                "pipe:1".into(),
            ]);
        }
        "ts" => {
            args.extend_from_slice(&[
                "-avoid_negative_ts".into(), "make_zero".into(),
                "-f".into(), "mpegts".into(),
                "pipe:1".into(),
            ]);
        }
        _ => {
            args.extend_from_slice(&[
                "-avoid_negative_ts".into(), "make_zero".into(),
                "-movflags".into(), "frag_keyframe+empty_moov+default_base_moof".into(),
                "-f".into(), "mp4".into(),
                "pipe:1".into(),
            ]);
        }
    }

    let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();

    let mut child = Command::new("ffmpeg")
        .args(&args_ref)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            warn!("Failed to spawn ffmpeg: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    let stdout = child
        .stdout
        .take()
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;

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

    // Reap the ffmpeg child process to prevent zombies
    let child_pid = child.id();
    tokio::spawn(async move {
        match child.wait().await {
            Ok(s) => tracing::debug!("ffmpeg pid {} exited: {}", child_pid.unwrap_or(0), s),
            Err(e) => tracing::warn!("ffmpeg wait error: {}", e),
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
                "-y", "-nostdin",
                "-f", "lavfi", "-i", "smptebars=duration=10:size=640x360:rate=30",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=10",
                "-c:v", "libx264", "-profile:v", "baseline", "-level", "3.0",
                "-pix_fmt", "yuv420p", "-preset", "ultrafast",
                "-c:a", "aac", "-b:a", "128k",
                "-movflags", "frag_keyframe+empty_moov+default_base_moof",
                "-f", "mp4",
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

#[cfg(test)]
mod tests {
    use super::*;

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
                index: 0, codec_type: "video".into(), codec_name: Some("h264".into()),
                pix_fmt: None, tags: HashMap::new(),
            },
            ProbeStream {
                index: 1, codec_type: "audio".into(), codec_name: Some("aac".into()),
                pix_fmt: None, tags: [("language".into(), "eng".into())].into(),
            },
            ProbeStream {
                index: 2, codec_type: "audio".into(), codec_name: Some("flac".into()),
                pix_fmt: None, tags: [("language".into(), "jpn".into())].into(),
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
                index: 2, codec_type: "subtitle".into(), codec_name: Some("ass".into()),
                pix_fmt: None, tags: [("language".into(), "eng".into())].into(),
            },
            ProbeStream {
                index: 3, codec_type: "subtitle".into(), codec_name: Some("hdmv_pgs_subtitle".into()),
                pix_fmt: None, tags: [("language".into(), "eng".into())].into(),
            },
        ];
        let result = find_subtitle_stream(&streams, "eng");
        assert_eq!(result, Some((2, "ass".into())));
    }

    #[test]
    fn test_find_subtitle_falls_back_to_bitmap() {
        let streams = vec![
            ProbeStream {
                index: 3, codec_type: "subtitle".into(), codec_name: Some("hdmv_pgs_subtitle".into()),
                pix_fmt: None, tags: [("language".into(), "eng".into())].into(),
            },
        ];
        let result = find_subtitle_stream(&streams, "eng");
        assert_eq!(result, Some((3, "hdmv_pgs_subtitle".into())));
    }

    #[test]
    fn test_subtitle_relative_index() {
        let streams = vec![
            ProbeStream {
                index: 0, codec_type: "video".into(), codec_name: None,
                pix_fmt: None, tags: HashMap::new(),
            },
            ProbeStream {
                index: 1, codec_type: "audio".into(), codec_name: None,
                pix_fmt: None, tags: HashMap::new(),
            },
            ProbeStream {
                index: 2, codec_type: "subtitle".into(), codec_name: Some("ass".into()),
                pix_fmt: None, tags: [("language".into(), "eng".into())].into(),
            },
            ProbeStream {
                index: 3, codec_type: "subtitle".into(), codec_name: Some("ass".into()),
                pix_fmt: None, tags: [("language".into(), "jpn".into())].into(),
            },
        ];
        assert_eq!(subtitle_relative_index(&streams, 2), 0); // first sub
        assert_eq!(subtitle_relative_index(&streams, 3), 1); // second sub
    }

    #[test]
    fn test_analyze_transcode_needs_copy() {
        let streams = vec![
            ProbeStream {
                index: 0, codec_type: "video".into(), codec_name: Some("h264".into()),
                pix_fmt: Some("yuv420p".into()), tags: HashMap::new(),
            },
            ProbeStream {
                index: 1, codec_type: "audio".into(), codec_name: Some("aac".into()),
                pix_fmt: None, tags: HashMap::new(),
            },
        ];
        assert_eq!(analyze_transcode_needs(&streams), (false, false));
    }

    #[test]
    fn test_analyze_transcode_needs_10bit() {
        let streams = vec![
            ProbeStream {
                index: 0, codec_type: "video".into(), codec_name: Some("h264".into()),
                pix_fmt: Some("yuv420p10le".into()), tags: HashMap::new(),
            },
            ProbeStream {
                index: 1, codec_type: "audio".into(), codec_name: Some("flac".into()),
                pix_fmt: None, tags: HashMap::new(),
            },
        ];
        assert_eq!(analyze_transcode_needs(&streams), (true, true));
    }
}
