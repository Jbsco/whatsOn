/*******************************************************************************
 *  Player Controller
 *
 *  Owns the player backend on a background task; the UI sends intents over a
 *  channel. The backend's calls use tokio (subprocess + IPC), so they must run
 *  on the runtime — keeping the backend in one task avoids threading it through
 *  the Dioxus render/effect model, which is sync and not tokio-aware.
 ******************************************************************************/

use crate::player::backend::PlayerBackend;
use crate::player::mpv::MpvBackend;
use tokio::sync::mpsc;

/// Intents the UI sends to the player.
/// (With the embedded player the channel is bypassed — commands route to the
/// GTK-thread queue in `embed` — so this is unused under native-embed.)
#[cfg_attr(all(feature = "native-embed", target_os = "linux"), allow(dead_code))]
enum PlayerCommand {
    Play { source: String, offset_secs: f64 },
    Stop,
}

/// Clone-cheap handle to the native player. Send intents from anywhere (e.g. a
/// Dioxus effect); they are applied on the backend task.
#[derive(Clone)]
pub struct PlayerController {
    #[cfg_attr(all(feature = "native-embed", target_os = "linux"), allow(dead_code))]
    tx: mpsc::UnboundedSender<PlayerCommand>,
}

impl PlayerController {
    /// Spawn the backend task. MUST be called from within a tokio runtime.
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<PlayerCommand>();
        tokio::spawn(async move {
            let mut backend = MpvBackend::new();
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    PlayerCommand::Play {
                        source,
                        offset_secs,
                    } => {
                        if let Err(e) = backend.play_url(&source, offset_secs).await {
                            tracing::warn!("mpv play failed: {}", e);
                        }
                    }
                    PlayerCommand::Stop => {
                        let _ = backend.stop().await;
                    }
                }
            }
        });
        Self { tx }
    }

    /// Play a source (URL or path) at an offset in seconds. With the embedded
    /// player (Linux, native-embed) this routes to the in-window libmpv
    /// surface; otherwise to the mpv subprocess backend.
    pub fn play(&self, source: String, offset_secs: f64, live: bool) {
        #[cfg(all(feature = "native-embed", target_os = "linux"))]
        {
            crate::player::embed::play(source, offset_secs, live);
        }
        #[cfg(not(all(feature = "native-embed", target_os = "linux")))]
        let _ = live;
        #[cfg(not(all(feature = "native-embed", target_os = "linux")))]
        {
            let _ = self.tx.send(PlayerCommand::Play {
                source,
                offset_secs,
            });
        }
    }

    /// Select the audio track by ffmpeg stream index (embedded player only).
    pub fn set_audio(&self, ff: Option<i64>) {
        #[cfg(all(feature = "native-embed", target_os = "linux"))]
        crate::player::embed::set_audio(ff);
        #[cfg(not(all(feature = "native-embed", target_os = "linux")))]
        let _ = ff;
    }

    /// Subtitle selection (embedded player only): None = default,
    /// Some(None) = off, Some(Some(i)) = ffmpeg stream index i.
    pub fn set_subs(&self, sel: Option<Option<i64>>) {
        #[cfg(all(feature = "native-embed", target_os = "linux"))]
        crate::player::embed::set_subs(sel);
        #[cfg(not(all(feature = "native-embed", target_os = "linux")))]
        let _ = sel;
    }

    /// Stop playback.
    pub fn stop(&self) {
        #[cfg(all(feature = "native-embed", target_os = "linux"))]
        {
            crate::player::embed::stop();
        }
        #[cfg(not(all(feature = "native-embed", target_os = "linux")))]
        {
            let _ = self.tx.send(PlayerCommand::Stop);
        }
    }
}
