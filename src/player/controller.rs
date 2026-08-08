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
enum PlayerCommand {
    Play { source: String, offset_secs: f64 },
    Stop,
}

/// Clone-cheap handle to the native player. Send intents from anywhere (e.g. a
/// Dioxus effect); they are applied on the backend task.
#[derive(Clone)]
pub struct PlayerController {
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

    /// Play a source (URL or path) at an offset in seconds.
    pub fn play(&self, source: String, offset_secs: f64) {
        let _ = self.tx.send(PlayerCommand::Play {
            source,
            offset_secs,
        });
    }

    /// Stop playback.
    pub fn stop(&self) {
        let _ = self.tx.send(PlayerCommand::Stop);
    }
}
