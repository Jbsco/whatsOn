/*******************************************************************************
 *  MPV Player Backend - subprocess + JSON IPC
 *
 *  One persistent IPC connection per mpv process. A reader task separates
 *  command replies (matched by request_id) from asynchronous events; observed
 *  properties (eof-reached, fullscreen, time-pos) latch into statics the UI
 *  facade polls, mirroring the embedded player's signal surface.
 *
 *  Transport is per-OS: a Unix socket on Unix, a named pipe on Windows. On
 *  Windows the video embeds by handing mpv the app's child window (--wid);
 *  on Unix without the embedded player mpv opens its own window (bring-up
 *  fallback).
 ******************************************************************************/

use crate::player::backend::{MediaTracks, PlayerBackend, TrackInfo};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, Mutex};
use tracing::{debug, info, warn};

/// Rising-edge end-of-file flag (from the observed eof-reached property);
/// consumed by the UI to drive queue advance, as the embedded player's is.
static EOF_SEEN: AtomicBool = AtomicBool::new(false);
static LAST_EOF: AtomicBool = AtomicBool::new(false);
/// mpv's fullscreen property (OSC button / double-click / f). The host owns
/// the real window; the UI observes this and applies it.
static FS_WANT: AtomicBool = AtomicBool::new(false);
/// #189: last fullscreen value seen as an actual mpv event, and whether an
/// unconsumed genuine flip is pending. Distinguishes real OSC/binding flips
/// from the static resets a respawn does (kill_existing), which must never
/// read as a user action.
static FS_LAST_EVENT: AtomicBool = AtomicBool::new(false);
static FS_EDGE: AtomicBool = AtomicBool::new(false);
/// Last observed playback position (seconds); frozen across a stop so the
/// slotless suspend path can snapshot it.
static TIME_POS: StdMutex<f64> = StdMutex::new(0.0);

/// Consume the end-of-file edge, if one occurred since the last call.
#[allow(dead_code)]
pub fn take_eof() -> bool {
    EOF_SEEN.swap(false, Ordering::AcqRel)
}

/// Whether mpv requests fullscreen (the host window applies it).
#[allow(dead_code)]
pub fn fs_active() -> bool {
    FS_WANT.load(Ordering::Acquire)
}

/// #189: consume a genuine mpv-side fullscreen flip (the OSC fullscreen
/// button), if one occurred since the last call. Respawn resets never
/// produce an edge.
#[allow(dead_code)]
pub fn take_fs_edge() -> Option<bool> {
    if FS_EDGE.swap(false, Ordering::AcqRel) {
        Some(FS_WANT.load(Ordering::Acquire))
    } else {
        None
    }
}

/// Last observed playback position in seconds.
#[allow(dead_code)]
pub fn position_secs() -> f64 {
    *TIME_POS.lock().unwrap()
}

type BoxRead = Box<dyn AsyncRead + Send + Unpin>;
type BoxWrite = Box<dyn AsyncWrite + Send + Unpin>;

#[cfg(unix)]
async fn connect_transport(path: &str) -> std::io::Result<(BoxRead, BoxWrite)> {
    let stream = tokio::net::UnixStream::connect(path).await?;
    let (r, w) = stream.into_split();
    Ok((Box::new(r), Box::new(w)))
}

#[cfg(windows)]
async fn connect_transport(path: &str) -> std::io::Result<(BoxRead, BoxWrite)> {
    use tokio::net::windows::named_pipe::ClientOptions;
    let client = ClientOptions::new().open(path)?;
    let (r, w) = tokio::io::split(client);
    Ok((Box::new(r), Box::new(w)))
}

/// The per-process IPC connection: serialized writer, reply routing, and the
/// reader task that also latches observed properties into the statics.
struct Conn {
    writer: Arc<Mutex<BoxWrite>>,
    pending: Arc<StdMutex<HashMap<u64, oneshot::Sender<serde_json::Value>>>>,
    next_id: AtomicU64,
    reader: tokio::task::JoinHandle<()>,
}

impl Conn {
    fn spawn(read: BoxRead, write: BoxWrite) -> Self {
        let pending: Arc<StdMutex<HashMap<u64, oneshot::Sender<serde_json::Value>>>> =
            Arc::new(StdMutex::new(HashMap::new()));
        let pending_r = pending.clone();
        let reader = tokio::spawn(async move {
            let mut lines = BufReader::new(read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                    continue;
                };
                if let Some(id) = v.get("request_id").and_then(|r| r.as_u64()) {
                    if let Some(tx) = pending_r.lock().unwrap().remove(&id) {
                        let _ = tx.send(v);
                    }
                    continue;
                }
                if v["event"].as_str() == Some("property-change") {
                    match v["name"].as_str() {
                        Some("eof-reached") => {
                            let eof = v["data"].as_bool().unwrap_or(false);
                            if eof && !LAST_EOF.load(Ordering::Acquire) {
                                EOF_SEEN.store(true, Ordering::Release);
                            }
                            LAST_EOF.store(eof, Ordering::Release);
                        }
                        Some("fullscreen") => {
                            let fs = v["data"].as_bool().unwrap_or(false);
                            FS_WANT.store(fs, Ordering::Release);
                            // #189: only a genuine event-level change is an
                            // edge (the OSC button); respawn resets are not.
                            if FS_LAST_EVENT.swap(fs, Ordering::AcqRel) != fs {
                                FS_EDGE.store(true, Ordering::Release);
                            }
                        }
                        Some("time-pos") => {
                            if let Some(t) = v["data"].as_f64() {
                                *TIME_POS.lock().unwrap() = t;
                            }
                        }
                        _ => {}
                    }
                }
            }
            debug!("mpv IPC reader ended");
        });
        Self {
            writer: Arc::new(Mutex::new(write)),
            pending,
            next_id: AtomicU64::new(1),
            reader,
        }
    }

    async fn request(&self, mut command: serde_json::Value) -> crate::Result<serde_json::Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        command["request_id"] = serde_json::json!(id);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let mut line = command.to_string();
        line.push('\n');
        {
            let mut w = self.writer.lock().await;
            w.write_all(line.as_bytes()).await?;
            w.flush().await?;
        }
        match tokio::time::timeout(std::time::Duration::from_secs(3), rx).await {
            Ok(Ok(v)) => Ok(v),
            _ => {
                self.pending.lock().unwrap().remove(&id);
                Err(crate::WhatsOnError::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "mpv IPC reply timed out",
                )))
            }
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// MPV player backend using subprocess + JSON IPC
pub struct MpvBackend {
    process: Option<Child>,
    ipc_path: String,
    conn: Option<Conn>,
}

fn ipc_path() -> String {
    let pid = std::process::id();
    #[cfg(windows)]
    {
        format!(r"\\.\pipe\whatson-mpv-{pid}")
    }
    #[cfg(not(windows))]
    {
        format!("/tmp/whatson-mpv-{pid}.sock")
    }
}

/// The mpv program to spawn: the bundled copy next to the client binary when
/// present (the Windows zip ships one), else whatever PATH provides.
fn mpv_program() -> std::path::PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir
                .join("mpv")
                .join(if cfg!(windows) { "mpv.exe" } else { "mpv" });
            if bundled.exists() {
                return bundled;
            }
        }
    }
    std::path::PathBuf::from("mpv")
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
            ipc_path: ipc_path(),
            conn: None,
        }
    }

    async fn send_command(&self, command: serde_json::Value) -> crate::Result<serde_json::Value> {
        match &self.conn {
            Some(c) => c.request(command).await,
            None => Err(crate::WhatsOnError::Io(std::io::Error::new(
                std::io::ErrorKind::NotConnected,
                "mpv is not running",
            ))),
        }
    }

    async fn send_command_fire(&self, command: serde_json::Value) -> crate::Result<()> {
        let _ = self.send_command(command).await?;
        Ok(())
    }

    async fn kill_existing(&mut self) {
        self.conn = None;
        if let Some(ref mut child) = self.process {
            let _ = child.kill().await;
            self.process = None;
        }
        #[cfg(unix)]
        {
            let _ = tokio::fs::remove_file(&self.ipc_path).await;
        }
        EOF_SEEN.store(false, Ordering::Release);
        LAST_EOF.store(false, Ordering::Release);
        FS_WANT.store(false, Ordering::Release);
        FS_LAST_EVENT.store(false, Ordering::Release);
        FS_EDGE.store(false, Ordering::Release);
    }

    /// Connect the IPC transport (mpv creates it at startup) and subscribe
    /// the observed properties.
    async fn connect(&mut self) -> crate::Result<()> {
        for _ in 0..50 {
            if let Ok((r, w)) = connect_transport(&self.ipc_path).await {
                self.conn = Some(Conn::spawn(r, w));
                for (i, prop) in ["eof-reached", "fullscreen", "time-pos"].iter().enumerate() {
                    let _ = self
                        .send_command_fire(serde_json::json!({
                            "command": ["observe_property", i as u64 + 1, prop]
                        }))
                        .await;
                }
                return Ok(());
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        }
        Err(crate::WhatsOnError::Io(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "mpv IPC transport did not appear within 5 seconds",
        )))
    }

    fn spawn_mpv(&mut self, source: &str, offset_secs: f64) -> crate::Result<Child> {
        let mut cmd = Command::new(mpv_program());
        cmd.arg(format!("--input-ipc-server={}", self.ipc_path))
            .arg(format!("--start={:.3}", offset_secs))
            .arg("--no-terminal")
            // Parity with the embedded player: hold the last frame at EOF so
            // eof-reached is observable and the next item opens unpaused.
            .arg("--keep-open=yes")
            .arg("--pause=no")
            // Hardware decode where safe: mpv defaults to software decoding,
            // which cannot hold 4K HEVC/HDR on modest CPUs (field: frequent
            // stutter on a 4K remux). auto-safe falls back to software when
            // the hardware path is unreliable.
            .arg("--hwdec=auto-safe")
            // #186: tag HTTP requests with this run's viewing identity so
            // the server counts this client by its lease, not its transfers.
            .arg(format!(
                "--http-header-fields=X-Whatson-Viewing: {}",
                crate::player::viewing_uid()
            ))
            // Default bindings act on the input the UI forwards over IPC.
            .arg("--input-default-bindings=yes");
        // On-screen controller: load the vendored osc.lua in place of mpv's
        // built-in so it can be adapted per content type (#139). Fall back to
        // the built-in OSC if the script could not be materialized.
        match crate::player::write_vendored_osc() {
            Some(p) => {
                cmd.arg("--osc=no").arg(format!("--script={}", p.display()));
            }
            None => {
                cmd.arg("--osc=yes");
            }
        }
        // Windows: render into the app's slot-tracked child window. Without a
        // surface (Unix subprocess fallback) mpv opens its own window.
        #[cfg(all(windows, feature = "native-player"))]
        {
            if let Some(wid) = crate::player::win::wid() {
                cmd.arg(format!("--wid={wid}"));
                // Fullscreen is app-owned: neutralize mpv's double-click
                // binding so its own --wid fullscreen path (which wedged the
                // window tree's shared input queue in the field) never runs.
                let conf = std::env::temp_dir().join("whatson-mpv-input.conf");
                if std::fs::write(&conf, "MBTN_LEFT_DBL ignore\n").is_ok() {
                    cmd.arg(format!("--input-conf={}", conf.display()));
                }
            } else {
                cmd.arg("--force-window=yes");
            }
            // Belt for a console-subsystem mpv build: never flash a console.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        #[cfg(not(all(windows, feature = "native-player")))]
        {
            cmd.arg("--force-window=yes");
        }
        cmd.arg(source);
        cmd.spawn().map_err(|e| {
            crate::WhatsOnError::Io(std::io::Error::new(
                e.kind(),
                format!("Failed to spawn mpv: {}", e),
            ))
        })
    }

    /// Start playback of a URL or path source, seeking to the given offset.
    /// e.g. an `http://…/api/raw/…` Direct Play URL mpv decodes natively.
    /// `live` marks broadcast (channel) content for the OSC (see #139).
    pub async fn play_url(
        &mut self,
        source: &str,
        offset_secs: f64,
        live: bool,
    ) -> crate::Result<()> {
        self.kill_existing().await;
        info!(
            "Starting mpv: {} at offset {:.1}s (live={})",
            source, offset_secs, live
        );
        let child = self.spawn_mpv(source, offset_secs)?;
        self.process = Some(child);
        self.connect().await?;
        debug!("mpv IPC connected");
        // Tell the vendored OSC whether this is broadcast (channel) content,
        // so it subtracts the transport controls that would desync wall-clock
        // playback (#139). VOD (queue) keeps the full controller.
        let _ = self
            .send_command_fire(serde_json::json!({
                "command": ["script-message", "whatson-osc-live", if live { "yes" } else { "no" }]
            }))
            .await;
        Ok(())
    }

    /// Forwarded input (Windows embed): injected mouse position wakes the
    /// OSC and tracks hover; buttons/wheel/keys drive mpv's own bindings.
    #[allow(dead_code)]
    pub async fn mouse(&self, x: i32, y: i32) {
        let _ = self
            .send_command_fire(serde_json::json!({"command": ["mouse", x, y]}))
            .await;
    }

    #[allow(dead_code)]
    pub async fn button(&self, down: bool) {
        let cmd = if down { "keydown" } else { "keyup" };
        let _ = self
            .send_command_fire(serde_json::json!({"command": [cmd, "MBTN_LEFT"]}))
            .await;
    }

    #[allow(dead_code)]
    pub async fn scroll(&self, up: bool) {
        let name = if up { "WHEEL_UP" } else { "WHEEL_DOWN" };
        let _ = self
            .send_command_fire(serde_json::json!({"command": ["keypress", name]}))
            .await;
    }

    /// #189: mirror the app-owned fullscreen state into mpv's property so
    /// the OSC icon tracks the real window state whichever path changed it.
    #[allow(dead_code)]
    pub async fn set_fullscreen_prop(&self, fs: bool) {
        let _ = self
            .send_command_fire(serde_json::json!({"command": ["set_property", "fullscreen", fs]}))
            .await;
    }

    #[allow(dead_code)]
    pub async fn key(&self, name: &str) {
        let _ = self
            .send_command_fire(serde_json::json!({"command": ["keypress", name]}))
            .await;
    }

    /// #179: how many tracks mpv currently reports (0 until file-loaded).
    async fn track_list_len(&self) -> usize {
        self.send_command(serde_json::json!({"command": ["get_property", "track-list"]}))
            .await
            .ok()
            .and_then(|r| r["data"].as_array().map(|a| a.len()))
            .unwrap_or(0)
    }

    /// #179: wait briefly for mpv's track list to populate after a load
    /// (the ff-index mapping needs it); false if it never did.
    async fn wait_tracks(&self) -> bool {
        for _ in 0..12 {
            if self.track_list_len().await > 0 {
                return true;
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;
        }
        false
    }

    /// #179: select audio by ffmpeg stream index (None restores default).
    #[allow(dead_code)]
    pub async fn set_audio_ff(&self, ff: Option<i64>) {
        let val = match ff {
            None => serde_json::json!("auto"),
            Some(i) => {
                if !self.wait_tracks().await {
                    return;
                }
                match self.track_id_for_ff("audio", i).await {
                    Some(id) => serde_json::json!(id),
                    None => return,
                }
            }
        };
        let _ = self
            .send_command_fire(serde_json::json!({"command": ["set_property", "aid", val]}))
            .await;
    }

    /// #179: subtitle selection: None = default, Some(None) = off,
    /// Some(Some(i)) = ffmpeg stream index i.
    #[allow(dead_code)]
    pub async fn set_subs_sel(&self, sel: Option<Option<i64>>) {
        let val = match sel {
            None => serde_json::json!("auto"),
            Some(None) => serde_json::json!("no"),
            Some(Some(i)) => {
                if !self.wait_tracks().await {
                    return;
                }
                match self.track_id_for_ff("sub", i).await {
                    Some(id) => serde_json::json!(id),
                    None => return,
                }
            }
        };
        let _ = self
            .send_command_fire(serde_json::json!({"command": ["set_property", "sid", val]}))
            .await;
    }

    /// Map a server-side ffmpeg stream index to mpv's own track id via
    /// track-list's ff-index field (same mapping the embedded player uses).
    #[allow(dead_code)]
    async fn track_id_for_ff(&self, kind: &str, ff_index: i64) -> Option<i64> {
        let resp = self
            .send_command(serde_json::json!({"command": ["get_property", "track-list"]}))
            .await
            .ok()?;
        resp["data"].as_array()?.iter().find_map(|t| {
            (t["type"].as_str() == Some(kind) && t["ff-index"].as_i64() == Some(ff_index))
                .then(|| t["id"].as_i64())
                .flatten()
        })
    }
}

impl PlayerBackend for MpvBackend {
    async fn play(&mut self, path: &Path, offset_secs: f64) -> crate::Result<()> {
        let source = path.to_string_lossy().to_string();
        self.play_url(&source, offset_secs, false).await
    }

    async fn stop(&mut self) -> crate::Result<()> {
        if self.process.is_some() {
            if self
                .send_command_fire(serde_json::json!({"command": ["quit"]}))
                .await
                .is_err()
            {
                warn!("Graceful quit failed, killing mpv process");
            }
            self.kill_existing().await;
        }
        Ok(())
    }

    async fn get_position(&self) -> crate::Result<f64> {
        let response = self
            .send_command(serde_json::json!({"command": ["get_property", "time-pos"]}))
            .await?;
        response["data"]
            .as_f64()
            .ok_or_else(|| crate::WhatsOnError::Parse("No time-pos in response".into()))
    }

    async fn select_audio_track(&mut self, index: usize) -> crate::Result<()> {
        let id = self
            .track_id_for_ff("audio", index as i64)
            .await
            .unwrap_or(index as i64 + 1);
        self.send_command_fire(serde_json::json!({"command": ["set_property", "aid", id]}))
            .await
    }

    async fn select_subtitle_track(&mut self, index: usize) -> crate::Result<()> {
        let id = self
            .track_id_for_ff("sub", index as i64)
            .await
            .unwrap_or(index as i64 + 1);
        self.send_command_fire(serde_json::json!({"command": ["set_property", "sid", id]}))
            .await
    }

    async fn get_tracks(&self) -> crate::Result<MediaTracks> {
        let response = self
            .send_command(serde_json::json!({"command": ["get_property", "track-list"]}))
            .await?;
        let mut tracks = MediaTracks::default();
        if let Some(track_list) = response["data"].as_array() {
            for track in track_list {
                let info = TrackInfo {
                    index: track["id"].as_u64().unwrap_or(0) as usize,
                    title: track["title"].as_str().map(String::from),
                    language: track["lang"].as_str().map(String::from),
                    codec: track["codec"].as_str().map(String::from),
                };
                match track["type"].as_str().unwrap_or("") {
                    "audio" => tracks.audio.push(info),
                    "sub" => tracks.subtitle.push(info),
                    _ => {}
                }
            }
        }
        Ok(tracks)
    }

    async fn set_paused(&mut self, paused: bool) -> crate::Result<()> {
        self.send_command_fire(serde_json::json!({"command": ["set_property", "pause", paused]}))
            .await
    }

    async fn seek(&mut self, position_secs: f64) -> crate::Result<()> {
        self.send_command_fire(serde_json::json!({"command": ["seek", position_secs, "absolute"]}))
            .await
    }

    async fn is_eof(&self) -> crate::Result<bool> {
        let response = self
            .send_command(serde_json::json!({"command": ["get_property", "eof-reached"]}))
            .await?;
        Ok(response["data"].as_bool().unwrap_or(false))
    }
}

impl Drop for MpvBackend {
    fn drop(&mut self) {
        if let Some(ref mut child) = self.process {
            let _ = child.start_kill();
        }
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&self.ipc_path);
        }
    }
}
