/*******************************************************************************
 *  Streaming - HTTP media streaming via ffmpeg transmux
 *
 *  Transmuxes any container (MKV, AVI, etc.) to fragmented MP4 on the fly
 *  using `ffmpeg -c copy`. No re-encoding — just repackages the container
 *  into a format browsers play natively. Seeks to the executor's current
 *  offset via `-ss` so clients receive the live position immediately.
 ******************************************************************************/

use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, StatusCode},
    response::Response,
};
use chrono::Utc;
use std::path::Path as FilePath;
use std::process::Stdio;
use tokio::process::Command;
use tokio_util::io::ReaderStream;
use tracing::{info, warn};

use crate::web::AppState;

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

/// Check if a video file needs transcoding for browser playback.
///
/// Runs ffprobe to detect codecs. Returns (needs_video_transcode, needs_audio_transcode).
/// - Video: 10-bit H.264, H.265, or non-H.264 codecs need re-encoding
/// - Audio: anything other than AAC/MP3/Opus needs transcoding
async fn probe_transcode_needs(path: &std::path::Path) -> (bool, bool) {
    let output = Command::new("ffprobe")
        .args([
            "-v", "quiet",
            "-select_streams", "v:0",
            "-show_entries", "stream=pix_fmt",
            "-of", "csv=p=0",
        ])
        .arg(path)
        .output()
        .await;

    let needs_video = match output {
        Ok(out) => {
            let pix_fmt = String::from_utf8_lossy(&out.stdout).trim().to_string();
            // 10-bit pixel formats aren't browser-compatible
            pix_fmt.contains("10le") || pix_fmt.contains("10be") || pix_fmt.contains("12")
        }
        Err(_) => false, // If ffprobe fails, try copy and hope for the best
    };

    let output = Command::new("ffprobe")
        .args([
            "-v", "quiet",
            "-select_streams", "a:0",
            "-show_entries", "stream=codec_name",
            "-of", "csv=p=0",
        ])
        .arg(path)
        .output()
        .await;

    let needs_audio = match output {
        Ok(out) => {
            let codec = String::from_utf8_lossy(&out.stdout).trim().to_string();
            // Only AAC, MP3, and Opus play natively in browsers inside MP4
            !matches!(codec.as_str(), "aac" | "mp3" | "opus")
        }
        Err(_) => true, // If ffprobe fails, transcode to be safe
    };

    (needs_video, needs_audio)
}

/// Stream media file for a channel via ffmpeg.
///
/// Probes the source to decide between transmux (`-c copy`, fast) and
/// transcode (re-encode incompatible codecs for browser playback).
/// Seeks to the executor's current offset via `-ss`.
pub async fn stream_channel(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
) -> Result<Response, StatusCode> {
    // Get current playback state to find the file path
    let playback = state
        .get_playback_state(&channel_id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;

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
            .body(Body::empty())
            .unwrap());
    }

    let offset = offset_secs;

    // Probe source codecs to determine if transcoding is needed
    let (needs_video_transcode, needs_audio_transcode) =
        probe_transcode_needs(file_path).await;

    let video_mode = if needs_video_transcode { "transcode" } else { "copy" };
    let audio_mode = if needs_audio_transcode { "transcode" } else { "copy" };
    info!(
        "Streaming '{}' for channel '{}': offset={:.1}s, duration={:.0}s, video={}, audio={}",
        block.primary_media.display_name(),
        channel_id,
        offset,
        media_duration,
        video_mode,
        audio_mode,
    );

    // Build ffmpeg args based on what needs transcoding
    let offset_str = format!("{:.3}", offset);
    let file_str = file_path.to_string_lossy();

    let mut args: Vec<&str> = vec![
        "-nostdin",
        "-loglevel", "error",    // suppress warnings (subtitle probe, fragment estimates)
        "-ss", &offset_str,
        "-i", file_str.as_ref(),
        "-map", "0:v:0",
        "-map", "0:a:0",
    ];

    // Video: copy 8-bit H.264, re-encode 10-bit/other to browser-safe H.264
    if needs_video_transcode {
        args.extend_from_slice(&[
            "-c:v", "libx264",
            "-pix_fmt", "yuv420p",
            "-preset", "veryfast",
            "-crf", "22",
        ]);
    } else {
        args.extend_from_slice(&["-c:v", "copy"]);
    }

    // Audio: copy AAC/MP3/Opus, transcode everything else to AAC
    if needs_audio_transcode {
        args.extend_from_slice(&["-c:a", "aac", "-b:a", "192k"]);
    } else {
        args.extend_from_slice(&["-c:a", "copy"]);
    }

    args.extend_from_slice(&[
        "-avoid_negative_ts", "make_zero",
        "-movflags", "frag_keyframe+empty_moov+default_base_moof",
        "-f", "mp4",
        "pipe:1",
    ]);

    let mut child = Command::new("ffmpeg")
        .args(&args)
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
    // "Broken pipe" is expected when the client disconnects (channel switch, page nav)
    if let Some(stderr) = child.stderr.take() {
        let ch_id = channel_id.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let mut buf = String::new();
            let mut reader = tokio::io::BufReader::new(stderr);
            if reader.read_to_string(&mut buf).await.is_ok() && !buf.is_empty() {
                let trimmed = buf.trim();
                // Broken pipe is normal when the client disconnects mid-stream
                if trimmed.contains("Broken pipe") && !trimmed.contains("Error opening") {
                    tracing::debug!("ffmpeg pipe closed [{}] (client disconnected)", ch_id);
                } else {
                    warn!("ffmpeg stderr [{}]: {}", ch_id, trimmed);
                }
            }
        });
    }

    // Reap the ffmpeg child process to prevent zombies.
    // When the client disconnects, the ReaderStream drops stdout, ffmpeg gets
    // SIGPIPE on its next write, and child.wait() completes.
    let child_pid = child.id();
    tokio::spawn(async move {
        match child.wait().await {
            Ok(s) => tracing::debug!("ffmpeg pid {} exited: {}", child_pid.unwrap_or(0), s),
            Err(e) => tracing::warn!("ffmpeg wait error: {}", e),
        }
    });

    let stream = ReaderStream::new(stdout);

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "video/mp4")
        .body(Body::from_stream(stream))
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
}
