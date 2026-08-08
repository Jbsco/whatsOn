/*******************************************************************************
 *  MPV Player Backend - Controls mpv via JSON IPC over Unix socket
 ******************************************************************************/

use crate::player::backend::{MediaTracks, PlayerBackend, TrackInfo};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tracing::{debug, info, warn};

const MPV_SOCKET_PATH: &str = "/tmp/whatson-mpv.sock";

/// MPV player backend using subprocess + JSON IPC
pub struct MpvBackend {
    process: Option<Child>,
    socket_path: PathBuf,
}

impl Default for MpvBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MpvBackend {
    pub fn new() -> Self {
        Self {
            process: None,
            socket_path: PathBuf::from(MPV_SOCKET_PATH),
        }
    }

    /// Send a JSON IPC command to mpv and return the response
    async fn send_command(&self, command: &serde_json::Value) -> crate::Result<serde_json::Value> {
        let mut stream = UnixStream::connect(&self.socket_path).await.map_err(|e| {
            crate::WhatsOnError::Io(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                format!("Failed to connect to mpv socket: {}", e),
            ))
        })?;

        let mut cmd_str = serde_json::to_string(command).map_err(|e| {
            crate::WhatsOnError::Parse(format!("Failed to serialize command: {}", e))
        })?;
        cmd_str.push('\n');

        stream.write_all(cmd_str.as_bytes()).await?;

        let mut reader = BufReader::new(stream);
        let mut response = String::new();
        reader.read_line(&mut response).await?;

        serde_json::from_str(&response)
            .map_err(|e| crate::WhatsOnError::Parse(format!("Failed to parse mpv response: {}", e)))
    }

    /// Send a command and ignore the response
    async fn send_command_fire(&self, command: &serde_json::Value) -> crate::Result<()> {
        let _ = self.send_command(command).await?;
        Ok(())
    }

    /// Kill any existing mpv process
    async fn kill_existing(&mut self) {
        if let Some(ref mut child) = self.process {
            let _ = child.kill().await;
            self.process = None;
        }
        // Clean up stale socket
        let _ = tokio::fs::remove_file(&self.socket_path).await;
    }

    /// Wait for the IPC socket to become available
    async fn wait_for_socket(&self) -> crate::Result<()> {
        for _ in 0..50 {
            if UnixStream::connect(&self.socket_path).await.is_ok() {
                return Ok(());
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        }
        Err(crate::WhatsOnError::Io(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "mpv IPC socket did not appear within 5 seconds",
        )))
    }

    /// Start playback of a URL or path source, seeking to the given offset.
    /// Like `play`, but takes a string source — e.g. an `http://…/api/raw/…`
    /// Direct Play URL that mpv opens and decodes natively.
    pub async fn play_url(&mut self, source: &str, offset_secs: f64) -> crate::Result<()> {
        self.kill_existing().await;
        let socket_arg = format!("--input-ipc-server={}", self.socket_path.display());
        info!("Starting mpv: {} at offset {}s", source, offset_secs);
        let child = Command::new("mpv")
            .arg(&socket_arg)
            .arg(format!("--start={}", offset_secs as i64))
            .arg("--no-terminal")
            .arg("--force-window=yes")
            .arg(source)
            .spawn()
            .map_err(|e| {
                crate::WhatsOnError::Io(std::io::Error::new(
                    e.kind(),
                    format!("Failed to spawn mpv: {}", e),
                ))
            })?;
        self.process = Some(child);
        self.wait_for_socket().await?;
        debug!("mpv IPC socket connected");
        Ok(())
    }
}

impl PlayerBackend for MpvBackend {
    async fn play(&mut self, path: &Path, offset_secs: f64) -> crate::Result<()> {
        self.kill_existing().await;

        let offset_str = format!("{}", offset_secs as i64);
        let socket_arg = format!("--input-ipc-server={}", self.socket_path.display());

        info!("Starting mpv: {:?} at offset {}s", path, offset_secs);

        let child = Command::new("mpv")
            .arg(&socket_arg)
            .arg(format!("--start={}", offset_str))
            .arg("--no-terminal")
            .arg("--force-window=yes")
            .arg(path)
            .spawn()
            .map_err(|e| {
                crate::WhatsOnError::Io(std::io::Error::new(
                    e.kind(),
                    format!("Failed to spawn mpv: {}", e),
                ))
            })?;

        self.process = Some(child);

        // Wait for IPC socket
        self.wait_for_socket().await?;
        debug!("mpv IPC socket connected");

        Ok(())
    }

    async fn stop(&mut self) -> crate::Result<()> {
        if self.process.is_some() {
            // Try graceful quit first
            let cmd = serde_json::json!({"command": ["quit"]});
            if self.send_command_fire(&cmd).await.is_err() {
                warn!("Graceful quit failed, killing mpv process");
            }
            self.kill_existing().await;
        }
        Ok(())
    }

    async fn get_position(&self) -> crate::Result<f64> {
        let cmd = serde_json::json!({"command": ["get_property", "time-pos"]});
        let response = self.send_command(&cmd).await?;

        response["data"]
            .as_f64()
            .ok_or_else(|| crate::WhatsOnError::Parse("No time-pos in response".into()))
    }

    async fn select_audio_track(&mut self, index: usize) -> crate::Result<()> {
        let cmd = serde_json::json!({"command": ["set_property", "aid", index + 1]});
        self.send_command_fire(&cmd).await
    }

    async fn select_subtitle_track(&mut self, index: usize) -> crate::Result<()> {
        let cmd = serde_json::json!({"command": ["set_property", "sid", index + 1]});
        self.send_command_fire(&cmd).await
    }

    async fn get_tracks(&self) -> crate::Result<MediaTracks> {
        let cmd = serde_json::json!({"command": ["get_property", "track-list"]});
        let response = self.send_command(&cmd).await?;

        let mut tracks = MediaTracks::default();

        if let Some(track_list) = response["data"].as_array() {
            for track in track_list {
                let track_type = track["type"].as_str().unwrap_or("");
                let info = TrackInfo {
                    index: track["id"].as_u64().unwrap_or(0) as usize,
                    title: track["title"].as_str().map(String::from),
                    language: track["lang"].as_str().map(String::from),
                    codec: track["codec"].as_str().map(String::from),
                };

                match track_type {
                    "audio" => tracks.audio.push(info),
                    "sub" => tracks.subtitle.push(info),
                    _ => {}
                }
            }
        }

        Ok(tracks)
    }

    async fn set_paused(&mut self, paused: bool) -> crate::Result<()> {
        let cmd = serde_json::json!({"command": ["set_property", "pause", paused]});
        self.send_command_fire(&cmd).await
    }

    async fn seek(&mut self, position_secs: f64) -> crate::Result<()> {
        let cmd = serde_json::json!({"command": ["seek", position_secs, "absolute"]});
        self.send_command_fire(&cmd).await
    }

    async fn is_eof(&self) -> crate::Result<bool> {
        let cmd = serde_json::json!({"command": ["get_property", "eof-reached"]});
        let response = self.send_command(&cmd).await?;
        Ok(response["data"].as_bool().unwrap_or(false))
    }
}

impl Drop for MpvBackend {
    fn drop(&mut self) {
        // Best-effort cleanup
        if let Some(ref mut child) = self.process {
            let _ = child.start_kill();
        }
        let _ = std::fs::remove_file(&self.socket_path);
    }
}
