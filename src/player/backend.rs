/*******************************************************************************
 *  Player Backend - Trait definition for media player implementations
 ******************************************************************************/

use std::path::Path;

/// Information about a media track (audio or subtitle)
#[derive(Debug, Clone)]
pub struct TrackInfo {
    pub index: usize,
    pub title: Option<String>,
    pub language: Option<String>,
    pub codec: Option<String>,
}

/// Available tracks for the currently loaded media
#[derive(Debug, Clone, Default)]
pub struct MediaTracks {
    pub audio: Vec<TrackInfo>,
    pub subtitle: Vec<TrackInfo>,
}

/// Trait for media player backends
pub trait PlayerBackend: Send + Sync {
    /// Start playback of a file, seeking to the given offset in seconds
    fn play(
        &mut self,
        path: &Path,
        offset_secs: f64,
    ) -> impl std::future::Future<Output = crate::Result<()>> + Send;

    /// Stop playback
    fn stop(&mut self) -> impl std::future::Future<Output = crate::Result<()>> + Send;

    /// Get current playback position in seconds
    fn get_position(&self) -> impl std::future::Future<Output = crate::Result<f64>> + Send;

    /// Select an audio track by index
    fn select_audio_track(
        &mut self,
        index: usize,
    ) -> impl std::future::Future<Output = crate::Result<()>> + Send;

    /// Select a subtitle track by index
    fn select_subtitle_track(
        &mut self,
        index: usize,
    ) -> impl std::future::Future<Output = crate::Result<()>> + Send;

    /// Get available tracks for the current media
    fn get_tracks(&self) -> impl std::future::Future<Output = crate::Result<MediaTracks>> + Send;

    /// Pause or resume playback
    fn set_paused(
        &mut self,
        paused: bool,
    ) -> impl std::future::Future<Output = crate::Result<()>> + Send;

    /// Seek to an absolute position in seconds
    fn seek(
        &mut self,
        position_secs: f64,
    ) -> impl std::future::Future<Output = crate::Result<()>> + Send;

    /// Whether playback has reached end-of-file (drives queue advance)
    fn is_eof(&self) -> impl std::future::Future<Output = crate::Result<bool>> + Send;
}
