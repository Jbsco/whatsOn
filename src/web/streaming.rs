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

/// Stream media file for a channel via ffmpeg transmux.
///
/// Spawns ffmpeg to remux the source file into fragmented MP4, seeking to the
/// current playback offset. The browser receives a standard MP4 stream that
/// plays natively without codec issues.
pub async fn stream_channel(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
) -> Result<Response, StatusCode> {
    // Demo mode has no real files to stream
    if state.is_demo {
        return Err(StatusCode::NOT_FOUND);
    }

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

    // Calculate offset into the current block with subsecond precision,
    // clamped to media duration
    let now = Utc::now();
    let offset_ms = now
        .signed_duration_since(block.start_time)
        .num_milliseconds()
        .max(0);
    let offset_secs = offset_ms as f64 / 1000.0;
    let media_duration_ms = block.primary_media.duration.num_milliseconds();
    let media_duration = media_duration_ms as f64 / 1000.0;
    let offset = if media_duration > 0.1 {
        offset_secs.min(media_duration - 0.1)
    } else {
        offset_secs
    };

    info!(
        "Streaming '{}' for channel '{}': offset={:.1}s, duration={:.0}s",
        block.primary_media.display_name(),
        channel_id,
        offset,
        media_duration,
    );

    // Spawn ffmpeg: transmux to fragmented MP4 from the current offset
    // -ss before -i: fast input seeking (starts on nearest keyframe, so
    //   A/V are in sync from the first frame). Subsecond precision helps
    //   ffmpeg pick the closest keyframe. Accuracy is limited to keyframe
    //   intervals (~2-10s depending on source encoding). Frame-accurate
    //   seeking would require re-encoding the initial GOP (future work).
    // -c copy: no re-encoding (source is h264+aac, browser-native)
    // -map: select only first video + audio (skip subtitles that break MP4)
    // -avoid_negative_ts make_zero: normalize timestamps after seek
    // -movflags: fragmented MP4 for streaming (no moov atom at end)
    // -f mp4 pipe:1: output to stdout
    let offset_str = format!("{:.3}", offset);
    let file_str = file_path.to_string_lossy();
    let mut child = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "warning",
            "-ss",
            &offset_str,
            "-i",
            file_str.as_ref(),
            "-map",
            "0:v:0",
            "-map",
            "0:a:0",
            "-c",
            "copy",
            "-avoid_negative_ts",
            "make_zero",
            "-movflags",
            "frag_keyframe+empty_moov+default_base_moof",
            "-f",
            "mp4",
            "pipe:1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            warn!("Failed to spawn ffmpeg: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    let stdout = child
        .stdout
        .take()
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;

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
