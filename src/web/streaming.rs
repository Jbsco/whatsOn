/*******************************************************************************
 *  Streaming - HTTP media streaming with range request support
 ******************************************************************************/

use axum::{
    body::Body,
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
};
use std::path::Path as FilePath;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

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

/// Stream media file for a channel
pub async fn stream_channel(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
    headers: HeaderMap,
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

    // Open file and get metadata
    let file = tokio::fs::File::open(file_path)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;

    let metadata = file
        .metadata()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let file_size = metadata.len();
    let content_type = mime_from_path(file_path);

    // Check for Range header
    if let Some(range_value) = headers.get(header::RANGE) {
        let range_str = range_value.to_str().map_err(|_| StatusCode::BAD_REQUEST)?;

        if let Some((start, end)) = parse_range(range_str, file_size) {
            let content_length = end - start + 1;

            // Seek to start position
            let mut file = file;
            file.seek(std::io::SeekFrom::Start(start))
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

            let stream = ReaderStream::new(file.take(content_length));

            return Ok(Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, content_type)
                .header(header::CONTENT_LENGTH, content_length)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {}-{}/{}", start, end, file_size),
                )
                .body(Body::from_stream(stream))
                .unwrap());
        } else {
            return Err(StatusCode::RANGE_NOT_SATISFIABLE);
        }
    }

    // No Range header — serve full file
    let stream = ReaderStream::new(file);

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, file_size)
        .header(header::ACCEPT_RANGES, "bytes")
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
