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
    Play {
        source: String,
        offset_secs: f64,
        live: bool,
    },
    Stop,
    // #148: forwarded input for the Windows child-window embed (the video
    // child is input-transparent; the UI captures and forwards, which is
    // also what wakes mpv's OSC).
    #[cfg(all(windows, feature = "native-player"))]
    Mouse {
        x: i32,
        y: i32,
    },
    #[cfg(all(windows, feature = "native-player"))]
    Button {
        down: bool,
    },
    #[cfg(all(windows, feature = "native-player"))]
    Scroll {
        up: bool,
    },
    #[cfg(all(windows, feature = "native-player"))]
    Key {
        name: String,
    },
    // #189: mirror app-owned fullscreen into mpv's property (OSC icon truth).
    #[cfg(all(windows, feature = "native-player"))]
    SetFsProp {
        fs: bool,
    },
    // #179: track selection by ffmpeg stream index (subprocess path).
    Audio {
        ff: Option<i64>,
    },
    Subs {
        sel: Option<Option<i64>>,
    },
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
                        live,
                    } => {
                        match backend.play_url(&source, offset_secs, live).await {
                            Err(e) => tracing::warn!("mpv play failed: {}", e),
                            Ok(()) => {
                                // #189: a play respawns mpv (fresh property
                                // state); re-mirror the app-owned fullscreen
                                // so the OSC icon starts truthful.
                                #[cfg(all(windows, feature = "native-player"))]
                                backend
                                    .set_fullscreen_prop(crate::player::win::fs_active())
                                    .await;
                            }
                        }
                    }
                    PlayerCommand::Stop => {
                        let _ = backend.stop().await;
                    }
                    #[cfg(all(windows, feature = "native-player"))]
                    PlayerCommand::Mouse { x, y } => backend.mouse(x, y).await,
                    #[cfg(all(windows, feature = "native-player"))]
                    PlayerCommand::Button { down } => backend.button(down).await,
                    #[cfg(all(windows, feature = "native-player"))]
                    PlayerCommand::Scroll { up } => backend.scroll(up).await,
                    #[cfg(all(windows, feature = "native-player"))]
                    PlayerCommand::Key { name } => backend.key(&name).await,
                    #[cfg(all(windows, feature = "native-player"))]
                    PlayerCommand::SetFsProp { fs } => backend.set_fullscreen_prop(fs).await,
                    PlayerCommand::Audio { ff } => backend.set_audio_ff(ff).await,
                    PlayerCommand::Subs { sel } => backend.set_subs_sel(sel).await,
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
        {
            let _ = self.tx.send(PlayerCommand::Play {
                source,
                offset_secs,
                live,
            });
        }
    }

    /// Select the audio track by ffmpeg stream index (None = default).
    pub fn set_audio(&self, ff: Option<i64>) {
        #[cfg(all(feature = "native-embed", target_os = "linux"))]
        crate::player::embed::set_audio(ff);
        #[cfg(not(all(feature = "native-embed", target_os = "linux")))]
        {
            let _ = self.tx.send(PlayerCommand::Audio { ff });
        }
    }

    /// Subtitle selection: None = default, Some(None) = off,
    /// Some(Some(i)) = ffmpeg stream index i.
    pub fn set_subs(&self, sel: Option<Option<i64>>) {
        #[cfg(all(feature = "native-embed", target_os = "linux"))]
        crate::player::embed::set_subs(sel);
        #[cfg(not(all(feature = "native-embed", target_os = "linux")))]
        {
            let _ = self.tx.send(PlayerCommand::Subs { sel });
        }
    }

    /// Forward pointer motion in viewport CSS coords (Windows embed): mapped
    /// to the video child and injected over IPC so the OSC wakes and tracks.
    #[allow(unused_variables)]
    pub fn pointer(&self, x: f64, y: f64) {
        #[cfg(all(windows, feature = "native-player"))]
        {
            match crate::player::win::map_point(x, y) {
                Some((px, py)) => {
                    crate::player::win::set_pointer_inside(true);
                    let _ = self.tx.send(PlayerCommand::Mouse { x: px, y: py });
                }
                None => crate::player::win::set_pointer_inside(false),
            }
        }
    }

    /// Forward a primary-button transition (Windows embed); only while the
    /// pointer maps inside the video.
    #[allow(unused_variables)]
    pub fn button(&self, down: bool) {
        #[cfg(all(windows, feature = "native-player"))]
        {
            if crate::player::win::pointer_inside() {
                let _ = self.tx.send(PlayerCommand::Button { down });
            }
        }
    }

    /// Forward a scroll step (Windows embed); only while the pointer maps
    /// inside the video.
    #[allow(unused_variables)]
    pub fn scroll(&self, up: bool) {
        #[cfg(all(windows, feature = "native-player"))]
        {
            if crate::player::win::pointer_inside() {
                let _ = self.tx.send(PlayerCommand::Scroll { up });
            }
        }
    }

    /// Forward a key (mpv key-name form) while the video owns input: pointer
    /// inside the video, or fullscreen active (Windows embed).
    #[allow(unused_variables)]
    pub fn key(&self, name: &str) {
        #[cfg(all(windows, feature = "native-player"))]
        {
            if crate::player::win::pointer_inside() || crate::player::win::fs_active() {
                let _ = self.tx.send(PlayerCommand::Key {
                    name: name.to_string(),
                });
            }
        }
    }

    /// #189: mirror app-owned fullscreen into mpv's property so the OSC
    /// icon tracks the real window state (Windows embed).
    #[allow(unused_variables)]
    pub fn set_fs_prop(&self, fs: bool) {
        #[cfg(all(windows, feature = "native-player"))]
        {
            let _ = self.tx.send(PlayerCommand::SetFsProp { fs });
        }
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
