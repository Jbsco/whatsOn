/*******************************************************************************
 *  FFmpeg Utils - FFmpeg helper functions
 ******************************************************************************/

use std::path::Path;

/// Check if FFmpeg tools are available
pub fn check_ffmpeg_available() -> bool {
    which::which("ffprobe").is_ok()
}

/// Get FFmpeg version
pub fn get_ffmpeg_version() -> Option<String> {
    use std::process::Command;
    
    let output = Command::new("ffmpeg")
        .args(["-version"])
        .output()
        .ok()?;
    
    let stdout = String::from_utf8(output.stdout).ok()?;
    stdout.lines().next().map(|s| s.to_string())
}

/// Validate media file
pub async fn validate_media_file(path: &Path) -> crate::Result<bool> {
    match ffprobe::ffprobe(path) {
        Ok(info) => Ok(info.format.duration.is_some()),
        Err(_) => Ok(false),
    }
}
