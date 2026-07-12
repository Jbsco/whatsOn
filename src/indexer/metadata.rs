/*******************************************************************************
 *  Metadata - FFmpeg/ffprobe integration for media metadata
 ******************************************************************************/

use crate::core::media::MediaMetadata;
use chrono::Duration;
use std::path::Path;

/// Metadata extractor using ffprobe
pub struct MetadataExtractor;

impl MetadataExtractor {
    /// Extract duration from media file using ffprobe
    pub async fn extract_duration(path: &Path) -> crate::Result<Duration> {
        // Use ffprobe to get duration
        let info = ffprobe::ffprobe(path)
            .map_err(|e| crate::WhatsOnError::FFmpeg(format!("ffprobe failed: {}", e)))?;

        // Extract duration from format info
        let format = info.format;
        let duration_str = format
            .duration
            .ok_or_else(|| crate::WhatsOnError::FFmpeg("No duration found".into()))?;

        let duration_secs: f64 = duration_str
            .parse()
            .map_err(|_| crate::WhatsOnError::Parse("Failed to parse duration".into()))?;

        Ok(Duration::milliseconds((duration_secs * 1000.0) as i64))
    }

    /// Extract complete metadata from media file (async wrapper).
    pub async fn extract_metadata(path: &Path) -> crate::Result<(Duration, MediaMetadata)> {
        Self::extract_metadata_sync(path)
    }

    /// Synchronous metadata extraction. `ffprobe::ffprobe` shells out to the
    /// ffprobe binary and blocks, so bulk indexing wraps this in
    /// `spawn_blocking` to run many probes concurrently off the async runtime.
    pub fn extract_metadata_sync(path: &Path) -> crate::Result<(Duration, MediaMetadata)> {
        let info = ffprobe::ffprobe(path)
            .map_err(|e| crate::WhatsOnError::FFmpeg(format!("ffprobe failed: {}", e)))?;

        let mut metadata = MediaMetadata::new();
        let mut duration = Duration::zero();

        // Extract format-level info
        let format = &info.format;

        // Duration
        if let Some(duration_str) = &format.duration {
            let duration_secs: f64 = duration_str
                .parse()
                .map_err(|_| crate::WhatsOnError::Parse("Failed to parse duration".into()))?;
            duration = Duration::milliseconds((duration_secs * 1000.0) as i64);
        }

        // Bitrate
        if let Some(bitrate_str) = &format.bit_rate {
            metadata.bitrate = bitrate_str.parse().ok();
        }

        // Metadata tags - ffprobe provides these but field names vary
        // For now, we skip tag extraction since FormatTags structure varies
        // TODO: Parse specific metadata tags based on ffprobe output

        // Extract stream info (for video dimensions, etc.)
        for stream in &info.streams {
            if stream.codec_type.as_deref() == Some("video") {
                // Width and height are i64 in ffprobe, convert to u32
                if let (Some(w), Some(h)) = (stream.width, stream.height) {
                    metadata.resolution = Some((w as u32, h as u32));
                }

                // Frame rate is a String, parse it
                let r = &stream.r_frame_rate;
                // Parse fraction like "30000/1001"
                if let Some((num, den)) = r.split_once('/') {
                    if let (Ok(n), Ok(d)) = (num.parse::<f64>(), den.parse::<f64>()) {
                        if d != 0.0 {
                            metadata.frame_rate = Some(n / d);
                        }
                    }
                }

                metadata.codec = stream.codec_name.clone();
                break; // Use first video stream
            }
        }

        Ok((duration, metadata))
    }

    /// Quick check if file is valid media
    pub async fn is_valid_media(path: &Path) -> bool {
        ffprobe::ffprobe(path).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // These tests would require actual media files
    // In a real test suite, we'd use test fixtures

    #[tokio::test]
    async fn test_invalid_file() {
        // Should fail gracefully on non-existent file
        let result = MetadataExtractor::extract_duration(Path::new("/nonexistent/file.mp4")).await;
        assert!(result.is_err());
    }
}
