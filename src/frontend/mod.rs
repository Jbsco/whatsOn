//! Dioxus Frontend for whatsOn
//!
//! Phase 3: Single Rust codebase for web (WASM) and desktop (native)
//! Replaces Askama templates and vanilla JS

use chrono::Utc;
use dioxus::prelude::*;
use std::collections::HashMap;
use std::path::PathBuf;

pub mod api;
pub mod components;
pub mod platform;
pub mod styles;
pub mod types;
pub mod websocket;

use api::get_current_playback;
use components::*;
use types::{ChannelInfo, PlaybackState, QueueMember, ScheduleBlockInfo, TimelineScale};

/// Global configuration state
#[derive(Clone, Debug, Default)]
pub struct AppConfig {
    pub config_path: Option<PathBuf>,
    pub web_port: u16,
    /// When set, the UI is a client of this central server (client-of-central)
    /// and no server is bundled; when None, the desktop bin runs the bundled
    /// server on `web_port` (standalone).
    pub server_url: Option<String>,
}

/// #68: per-device kid mode — soft enforcement (hides mature channels from
/// the grid, guide, and channel selector on THIS browser). Set by an adult,
/// persisted in localStorage; server-side enforcement arrives with accounts
/// (#70).
#[derive(Clone, Copy, PartialEq, Default)]
pub struct KidMode(pub bool);

/// #66: whether this client may use the admin surface. Today the verdict
/// comes from the optional management-network fence; at #70 it becomes the
/// session role. Drives tab VISIBILITY only — the server enforces
/// regardless. Defaults to true (fail-open UI) until the probe answers.
#[derive(Clone, Copy, PartialEq)]
pub struct IsAdmin(pub bool);

/// #63: the channel-builder working copy, held at app level so navigating
/// away from the Config page (e.g. to stop a stream that blocks Apply)
/// never discards edits. Cleared on Apply or explicit Discard.
#[derive(Clone, Default)]
pub struct ConfigDraft(pub Option<crate::core::config::AppConfig>);

/// #120: this device's place among queue sessions. Its id and nickname are
/// kept in the device's local storage, as is its choice between its own
/// queue and the one everyone shares.
#[derive(Clone, PartialEq, Default)]
pub struct QueueSession {
    pub client: String,
    pub nickname: String,
    /// True for this device's own queue, false for "Everyone".
    pub own: bool,
    /// Another device's session that this one has joined. It counts before
    /// `own`, and is not kept across a reload.
    pub joined: Option<String>,
    /// False until the stored values are read and the session is open.
    pub ready: bool,
}

impl QueueSession {
    /// Id of the session that this device is on. None is "Everyone".
    pub fn session_id(&self) -> Option<String> {
        match &self.joined {
            Some(other) => Some(other.clone()),
            None => (self.own && !self.client.is_empty()).then(|| self.client.clone()),
        }
    }

    /// What the picker shows as chosen: "own", "everyone", or the id of
    /// another device's session.
    pub fn picked(&self) -> String {
        match &self.joined {
            Some(other) => other.clone(),
            None if self.own => "own".to_string(),
            None => "everyone".to_string(),
        }
    }
}

/// #120: what the server last said about the session this device is on.
#[derive(Clone, PartialEq, Default)]
pub struct SessionCrew {
    pub you_drive: bool,
    pub driver_name: Option<String>,
    pub members: Vec<QueueMember>,
    /// Every session, for the picker.
    pub sessions: Vec<api::SessionInfo>,
}

/// Makes `own` the queue that this client's calls and streams mean, in the
/// Rust API layer and in the player's script alike.
pub(crate) fn apply_queue_session(session: &QueueSession) {
    let id = session.session_id();
    document::eval(&format!(
        "window.__whatsonSession = '{}'; window.__whatsonClient = '{}';",
        id.as_deref().unwrap_or(""),
        session.client
    ));
    api::set_queue_session(id);
}

/// Reloads the web player onto the queue that this device now means, at the
/// position the server gives for its first item. Does nothing when the
/// player is on another channel or is not a web player.
pub(crate) async fn reload_queue_player() {
    let start = api::get_queue()
        .await
        .ok()
        .and_then(|q| q.current.map(|c| c.offset_seconds.max(0)))
        .unwrap_or(0);
    document::eval(&format!(
        "(function(){{var v=document.getElementById('{}'); if(v&&v._reload&&v._channelId==='queue'){{v._reload('{}/api/stream/queue?r='+Date.now()+'&start={}');}}}})()",
        components::SHELL_VIDEO_ID,
        api::api_base_url(),
        start
    ));
}

/// The nickname that typed text gives a device: the text without outer
/// spaces, at most 40 characters, or the default when nothing is left.
pub(crate) fn nickname_from(text: &str, client: &str) -> String {
    let cleaned: String = text.trim().chars().take(40).collect();
    if cleaned.is_empty() {
        default_nickname(client)
    } else {
        cleaned
    }
}

/// A nickname for a device that has none yet: "Device" and the tail of its
/// id.
pub(crate) fn default_nickname(client: &str) -> String {
    let tail: String = client
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("Device {tail}")
}

/// Channels a kid-mode device is allowed to surface.
pub(crate) fn family_filter(channels: &[ChannelInfo], kid: bool) -> Vec<ChannelInfo> {
    if kid {
        channels.iter().filter(|c| !c.mature).cloned().collect()
    } else {
        channels.to_vec()
    }
}

/// Global state for the persistent player shell: which channel (or the
/// queue) the one always-mounted player is tuned to. Mode (full vs docked)
/// derives from the current route, not from state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShellPlayerState {
    pub channel: Option<String>,
}

/// #166: a newer build than this one is available. Native: the server offers
/// a client artifact whose version differs from the running build. Web: the
/// server's version differs from the bundle's baked identity (a stale tab
/// after a deploy, #119). Shown as the brand asterisk on every screen and in
/// the home status section: pink for a native update, cyan for a browser tab
/// that needs a manual refresh (#239).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UpdateAvailable(pub bool);

/// Main App component with routing
#[component]
pub fn App() -> Element {
    // Provide config via context
    use_context_provider(|| Signal::new(AppConfig::default()));
    // The persistent player's tuned channel — shared by every page
    use_context_provider(|| Signal::new(ShellPlayerState::default()));
    // #63: builder draft survives navigation
    use_context_provider(|| Signal::new(ConfigDraft::default()));
    // #132: provide the native player handle (desktop with native-player)
    #[cfg(feature = "native-player")]
    use_context_provider(|| GLOBAL_PLAYER.lock().unwrap().clone());
    // #66: probe whether this client is on an admin network (tab visibility)
    let mut admin_boot = use_context_provider(|| Signal::new(IsAdmin(true)));
    use_future(move || async move {
        let verdict = api::get_admin_check().await;
        admin_boot.set(IsAdmin(verdict));
    });
    // #68: kid mode, read once from this device's localStorage
    let mut kid_boot = use_context_provider(|| Signal::new(KidMode::default()));
    use_future(move || async move {
        let mut ev = document::eval("dioxus.send(window.localStorage.getItem('whatson-kid-mode'))");
        if let Ok(v) = ev.recv::<serde_json::Value>().await {
            if v.as_str() == Some("1") {
                kid_boot.set(KidMode(true));
            }
        }
    });
    // #120: this device's queue session. Its id is made once and kept; its
    // own queue is the default, and "Everyone" stays one choice away.
    let mut session_boot = use_context_provider(|| Signal::new(QueueSession::default()));
    use_future(move || async move {
        let mut ev = document::eval(
            r#"(function() {
                var ls = window.localStorage;
                var id = ls.getItem('whatson-client-id');
                if (!id) {
                    id = 'dev-' + Date.now().toString(36) + '-' + Math.floor(Math.random() * 4294967296).toString(36);
                    ls.setItem('whatson-client-id', id);
                }
                dioxus.send([id, ls.getItem('whatson-nickname') || '', ls.getItem('whatson-queue-session') || 'own']);
            })()"#,
        );
        let mut session = QueueSession::default();
        if let Ok(stored) = ev.recv::<Vec<String>>().await {
            if let [client, nickname, choice] = stored.as_slice() {
                session.client = client.clone();
                session.nickname = if nickname.trim().is_empty() {
                    default_nickname(client)
                } else {
                    nickname.clone()
                };
                session.own = choice != "everyone";
            }
        }
        // A server that cannot open a session (an older one, or a fenced-off
        // client) leaves this device on the queue everyone shares.
        if session.client.is_empty()
            || api::open_session(&session.client, &session.nickname)
                .await
                .is_err()
        {
            session.own = false;
        }
        session.ready = true;
        apply_queue_session(&session);
        let own = session.own;
        session_boot.set(session);
        // A player that opened the queue channel before this point opened
        // the shared queue. On a device with a queue of its own it starts
        // over on that one.
        if own {
            reload_queue_player().await;
        }
    });
    // #120: every five seconds this device says which session it is on, and
    // learns who else is there, who drives, and which sessions exist. A
    // joined session that is gone sends it back to its own queue.
    let mut crew_boot = use_context_provider(|| Signal::new(SessionCrew::default()));
    use_future(move || async move {
        loop {
            let now = session_boot.peek().clone();
            if now.ready && !now.client.is_empty() {
                let on = now.session_id().unwrap_or_else(|| "everyone".to_string());
                match api::present(&on).await {
                    Ok(info) => {
                        let crew = SessionCrew {
                            you_drive: info.you_drive,
                            driver_name: info.driver_name,
                            members: info.members,
                            sessions: info.sessions,
                        };
                        if *crew_boot.peek() != crew {
                            crew_boot.set(crew);
                        }
                    }
                    Err(true) if now.joined.is_some() => {
                        let mut back = now.clone();
                        back.joined = None;
                        apply_queue_session(&back);
                        session_boot.set(back);
                        reload_queue_player().await;
                    }
                    Err(_) => {}
                }
            }
            platform::sleep_secs(5).await;
        }
    });
    // #177: window-geometry persistence. Recenter once if the restored rect
    // no longer intersects any connected monitor, then save the normal
    // geometry (and the maximized flag) on debounced change. Fullscreen
    // never persists.
    #[cfg(feature = "desktop")]
    use_future(move || async move {
        let w = dioxus::desktop::window();
        {
            let pos = w.outer_position().unwrap_or_default();
            let size = w.inner_size();
            let visible = w.available_monitors().any(|m| {
                let mp = m.position();
                let ms = m.size();
                pos.x < mp.x + ms.width as i32
                    && pos.x + size.width as i32 > mp.x
                    && pos.y < mp.y + ms.height as i32
                    && pos.y + size.height as i32 > mp.y
            });
            if !visible {
                use dioxus::desktop::tao::dpi::PhysicalPosition;
                w.set_outer_position(PhysicalPosition::new(80, 80));
            }
        }
        let mut last = load_window_state();
        loop {
            platform::sleep_secs(2).await;
            if w.fullscreen().is_some() {
                continue;
            }
            #[cfg(native_surface)]
            if crate::player::native::fs_active() {
                continue;
            }
            let cur = if w.is_maximized() {
                // Keep the last known normal rect; only the flag changes.
                last.map(|s| WindowState {
                    maximized: true,
                    ..s
                })
            } else {
                w.outer_position().ok().map(|p| WindowState {
                    x: p.x,
                    y: p.y,
                    w: w.inner_size().width,
                    h: w.inner_size().height,
                    maximized: false,
                })
            };
            if let Some(cur) = cur {
                if last != Some(cur) {
                    last = Some(cur);
                    save_window_state(&cur);
                }
            }
        }
    });

    // #166: update availability, visible from any screen (brand asterisk).
    // Native compares the server's offered client artifact to the running
    // build; web compares the server's version to the bundle's baked
    // identity (stale tab after a deploy, #119). Polled at the home status
    // cadence (#187) so a fresh deploy surfaces within seconds; the check is
    // one /health or /api/clients request, millisecond-cheap server-side.
    let mut update_boot = use_context_provider(|| Signal::new(UpdateAvailable(false)));
    use_future(move || async move {
        loop {
            let behind = if cfg!(target_arch = "wasm32") {
                api::get_health()
                    .await
                    .ok()
                    .map(|h| h.version != crate::BUILD_VERSION)
                    .unwrap_or(false)
            } else {
                api::get_clients()
                    .await
                    .ok()
                    .and_then(|c| c.first().map(|a| a.version != crate::BUILD_VERSION))
                    .unwrap_or(false)
            };
            if update_boot.peek().0 != behind {
                update_boot.set(UpdateAvailable(behind));
            }
            platform::sleep_secs(5).await;
        }
    });

    rsx! {
        // Inject CSS inline to ensure it works in both web and desktop
        style {
            dangerous_inner_html: styles::CSS_STYLES
        }
        Router::<Route> {}
    }
}

mod config_fields;
mod route;
pub use route::Route;

/// #177: persisted window geometry — the normal (not maximized, not
/// fullscreen) outer position and inner size in physical pixels, plus
/// whether the window was maximized. Saved on debounced change (the desktop
/// event loop exits inside the framework on close, so exit-time saving can
/// never run) and restored at launch.
#[cfg(feature = "desktop")]
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct WindowState {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    maximized: bool,
}

#[cfg(feature = "desktop")]
fn window_state_path() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("whatsOn").join("window.json"))
}

#[cfg(feature = "desktop")]
fn load_window_state() -> Option<WindowState> {
    let p = window_state_path()?;
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

#[cfg(feature = "desktop")]
fn save_window_state(s: &WindowState) {
    let Some(p) = window_state_path() else { return };
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string(s) {
        let _ = std::fs::write(p, json);
    }
}

/// Launch the Dioxus application with configuration
pub fn launch_app_with_config(config: AppConfig) {
    // Point the API client at the configured central server, or the bundled
    // localhost server when running standalone.
    let api_url = config
        .server_url
        .clone()
        .unwrap_or_else(|| format!("http://localhost:{}", config.web_port));
    api::set_api_base_url(api_url);

    // #132: native player — spawn the backend task now (we are inside the tokio
    // runtime) and stash the handle for App() to provide via context.
    #[cfg(feature = "native-player")]
    {
        *GLOBAL_PLAYER.lock().unwrap() = Some(crate::player::controller::PlayerController::spawn());
    }

    // Store config in a global that's accessible to the app
    *GLOBAL_CONFIG.lock().unwrap() = Some(config);

    // Name the window (the default reads "Dioxus App"). Full title-bar
    // replacement (header window controls + drag region) is #142.
    #[cfg(feature = "desktop")]
    {
        use dioxus::desktop::{tao::window::Icon, Config, WindowBuilder};
        // #174: window/taskbar icon from the embedded PNG. Windows has no
        // other runtime source (the exe carries no icon resource); on Linux
        // the embedded player additionally sets the GTK window icon.
        fn window_icon() -> Option<Icon> {
            static ICON: &[u8] = include_bytes!("../../assets/icon/whatson-128.png");
            let mut reader = png::Decoder::new(ICON).read_info().ok()?;
            let mut buf = vec![0u8; reader.output_buffer_size()];
            let info = reader.next_frame(&mut buf).ok()?;
            buf.truncate(info.buffer_size());
            let rgba = match info.color_type {
                png::ColorType::Rgba => buf,
                png::ColorType::Rgb => buf
                    .chunks(3)
                    .flat_map(|p| [p[0], p[1], p[2], 0xff])
                    .collect(),
                _ => return None,
            };
            Icon::from_rgba(rgba, info.width, info.height).ok()
        }
        // #177: restore the persisted geometry; the post-launch guard in
        // App() recenters if the saved rect no longer intersects a monitor.
        let mut wb = WindowBuilder::new()
            .with_title("whatsOn")
            .with_decorations(false);
        if let Some(s) = load_window_state() {
            use dioxus::desktop::tao::dpi::{PhysicalPosition, PhysicalSize};
            wb = wb
                .with_position(PhysicalPosition::new(s.x, s.y))
                .with_inner_size(PhysicalSize::new(s.w, s.h))
                .with_maximized(s.maximized);
        }
        // Chromeless: the app header is the title bar (drag region +
        // window controls live there, #142).
        let mut window_config = Config::new().with_window(wb);
        if let Some(icon) = window_icon() {
            window_config = window_config.with_icon(icon);
        }
        dioxus::LaunchBuilder::desktop()
            .with_cfg(window_config)
            .launch(App);
    }
    #[cfg(not(feature = "desktop"))]
    dioxus::launch(App);
}

/// Launch the Dioxus application (legacy API)
pub fn launch_app() {
    launch_app_with_config(AppConfig::default());
}

/// Global configuration storage (initialized before Dioxus runtime)
use std::sync::Mutex;
static GLOBAL_CONFIG: Mutex<Option<AppConfig>> = Mutex::new(None);

/// #132: native player handle, set at launch, provided to the app via context.
#[cfg(feature = "native-player")]
static GLOBAL_PLAYER: Mutex<Option<crate::player::controller::PlayerController>> = Mutex::new(None);

/// Get the global config (call from within components using use_hook or similar)
pub fn get_global_config() -> AppConfig {
    GLOBAL_CONFIG.lock().unwrap().clone().unwrap_or_default()
}

/// Home page - matches existing HTML structure
#[component]
pub fn Home() -> Element {
    // Fetch channels from the backend API
    let channels_resource = use_resource(api::get_channels);
    // #166: shared update-availability (brand asterisk source); read before
    // the artifact resource so that resource can refetch when it flips.
    let update_avail = use_context::<Signal<UpdateAvailable>>();
    // #134: native-client artifacts the server offers for download;
    // refetched when update availability flips so the update button and its
    // version note appear live while sitting on Home.
    let clients_resource = use_resource(move || {
        let _ = update_avail();
        api::get_clients()
    });
    // #153: native self-update status line
    let update_status = use_signal(String::new);
    // #173: in-flight guard — the update button greys out and ignores
    // clicks while the updater runs; the status line renders in the
    // accent pink alongside.
    let updating = use_signal(|| false);
    // #68: top-level context read (hook discipline — see ShellPlayer)
    let kid = use_context::<Signal<KidMode>>();
    // #163: server health + round-trip latency, polled while Home is shown.
    let mut health = use_signal(|| Option::<Result<(api::HealthInfo, i64), String>>::None);
    use_future(move || async move {
        loop {
            let t0 = Utc::now();
            let res = api::get_health().await;
            let ms = (Utc::now() - t0).num_milliseconds();
            health.set(Some(res.map(|h| (h, ms)).map_err(|e| e.to_string())));
            platform::sleep_secs(5).await;
        }
    });
    // #163: status rows precomputed as plain strings. Lights are binary:
    // green = reachable / index fresh (48h), grey otherwise.
    let (srv_light, srv_text, streams_row, lib_row) = match health.read().as_ref() {
        Some(Ok((h, ms))) => {
            let lib_n = h
                .library_items
                .map(|n| n.to_string())
                .unwrap_or_else(|| "?".to_string());
            let lib = match h
                .library_indexed_at
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            {
                Some(t) => {
                    let fresh = Utc::now()
                        .signed_duration_since(t.with_timezone(&Utc))
                        .num_hours()
                        < 48;
                    (
                        if fresh {
                            "status-light ok"
                        } else {
                            "status-light"
                        },
                        format!(
                            "Library {} items · indexed {}",
                            lib_n,
                            t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
                        ),
                    )
                }
                None => (
                    "status-light",
                    format!("Library {} items · index time unknown", lib_n),
                ),
            };
            (
                "status-light ok",
                format!("Server {} · {} ms", h.version, ms),
                Some(format!(
                    "{} active stream(s) · {} channels",
                    h.active_streams, h.channels
                )),
                Some(lib),
            )
        }
        Some(Err(_)) => ("status-light", "Server unreachable".to_string(), None, None),
        None => ("status-light", "Checking server…".to_string(), None, None),
    };

    rsx! {
        Layout {
            main {
                class: "home",

                section {
                    class: "welcome",
                    h2 { "Welcome to whatsOn" }
                    p { "Your personal TV scheduler. Browse channels, view the Channel Guide, or start watching." }
                }

                section {
                    class: "channels",
                    h3 { "Available Channels" }

                    match channels_resource.read().as_ref() {
                        Some(Ok(channels)) => rsx! {
                            ChannelGrid {
                                channels: family_filter(channels, kid().0)
                            }
                        },
                        Some(Err(e)) => rsx! {
                            div {
                                class: "error-message",
                                "Error loading channels: {e}"
                            }
                        },
                        None => rsx! {
                            div {
                                class: "loading",
                                "Loading channels..."
                            }
                        },
                    }
                }

                section {
                    class: "quick-actions",
                    h3 { "Status" }
                    // #163: diagnostics replace the redundant navigation
                    // buttons (the header tabs and the channel grid above
                    // already reach every page).
                    div {
                        class: "status-rows",
                        div {
                            class: "status-row",
                            span { class: "{srv_light}" }
                            span { "{srv_text}" }
                        }
                        if let Some(t) = streams_row {
                            div {
                                class: "status-row",
                                span { class: "status-light spacer" }
                                span { "{t}" }
                            }
                        }
                        if let Some((l, t)) = lib_row {
                            div {
                                class: "status-row",
                                span { class: "{l}" }
                                span { "{t}" }
                            }
                        }
                        // #166/#119: a stale browser tab learns it is behind
                        // (the native client has the update button below).
                        if cfg!(target_arch = "wasm32") && update_avail().0 {
                            div {
                                class: "status-row",
                                span { class: "status-light spacer" }
                                span {
                                    class: "status-refresh",
                                    "A newer build is live on the server: hard-refresh this page to update"
                                }
                            }
                        }
                    }
                    div {
                        class: "action-buttons",
                        // #134/#153: the native client's one-click update,
                        // shown only while the server offers a build that
                        // differs from this one (#166 detection); with no
                        // update on offer the button has nothing to do. A
                        // browser cannot execute scripts, so the web keeps
                        // the click-to-copy one-liners as its pathway.
                        if !cfg!(target_arch = "wasm32")
                            && update_avail().0
                            && clients_resource
                                .read()
                                .as_ref()
                                .and_then(|r| r.as_ref().ok())
                                .map(|c| !c.is_empty())
                                .unwrap_or(false)
                        {
                            button {
                                class: "btn btn-secondary",
                                disabled: updating(),
                                title: "Runs this server's install script and updates in place",
                                onclick: move |_| {
                                    #[cfg(not(target_arch = "wasm32"))]
                                    if !updating() {
                                        run_self_update(update_status, updating);
                                    }
                                },
                                "Install / Update Native Client"
                                // Update availability, pink, on the button
                                // itself (the footer already shows the
                                // running version).
                                if let Some(offered) = clients_resource
                                    .read()
                                    .as_ref()
                                    .and_then(|r| r.as_ref().ok())
                                    .and_then(|c| c.first())
                                    .map(|c| c.version.clone())
                                    .filter(|v| v != crate::BUILD_VERSION)
                                {
                                    span { class: "update-available", "{offered} update available" }
                                }
                            }
                        }
                    }
                    if !update_status.read().is_empty() {
                        p {
                            class: if updating() { "install-hint status-update" } else { "install-hint" },
                            "{update_status}"
                        }
                    }
                    // One-line installers, pair-bound to this server (re-run =
                    // update). On the web they are click-to-copy (a browser
                    // cannot execute them) and always shown; the native client
                    // shows its own platform's line only alongside the update
                    // button, as the preview of exactly what it runs.
                    if let Some(Ok(clients)) = clients_resource.read().as_ref() {
                        if (cfg!(target_arch = "wasm32")
                            || (cfg!(target_os = "linux") && update_avail().0))
                            && clients.iter().any(|c| c.os == "linux")
                        {
                            InstallHint {
                                label: "Linux install/update".to_string(),
                                line: format!("curl -fsSL {}/install.sh | sh", api::api_base_url()),
                            }
                        }
                        if (cfg!(target_arch = "wasm32")
                            || (cfg!(windows) && update_avail().0))
                            && clients.iter().any(|c| c.os == "windows")
                        {
                            InstallHint {
                                label: "Windows install/update".to_string(),
                                line: format!("irm {}/install.ps1 | iex", api::api_base_url()),
                            }
                        }
                    }
                }
            }
        }
    }
}

/// #80: narrow viewports open the guide at the two-hour span. Width is
/// only knowable in the browser; native/desktop keeps the wide default.
fn default_guide_scale() -> TimelineScale {
    #[cfg(target_arch = "wasm32")]
    {
        let narrow = web_sys::window()
            .and_then(|w| w.inner_width().ok())
            .and_then(|v| v.as_f64())
            .is_some_and(|w| w <= 768.0);
        if narrow {
            return TimelineScale::TwoHours;
        }
    }
    TimelineScale::FourHours
}

/// Channel Guide page - matches existing HTML structure
#[component]
pub fn Guide() -> Element {
    // #80: phones default to the two-hour span — four hours across a
    // ~300 px strip renders typical programs as unreadable slivers.
    let mut scale = use_signal(default_guide_scale);
    // The guide's selection is the shared player's channel (#230): a click on
    // a row and the player's own dropdown both set it, so the row highlight
    // and Channel info follow either. The queue is not a guide row.
    let mut shell = use_context::<Signal<ShellPlayerState>>();
    let selected_channel = use_memo(move || {
        shell
            .read()
            .channel
            .clone()
            .filter(|id| id.as_str() != "queue")
    });

    // Fetch channels from backend
    let channels_resource = use_resource(api::get_channels);
    // #68: top-level context read (hook discipline — see ShellPlayer)
    let kid = use_context::<Signal<KidMode>>();

    // Refresh counter — incremented periodically to trigger schedule re-fetch
    let mut refresh_counter = use_signal(|| 0u32);

    // Auto-refresh schedules every 60 seconds
    // use_future is lifecycle-aware: cancelled when the component unmounts
    use_future(move || async move {
        loop {
            platform::sleep_secs(60).await;
            refresh_counter.set(refresh_counter() + 1);
        }
    });

    // Fetch schedules for ALL channels — concurrently: fetching 8 channels
    // one-by-one serialized the round trips and made the guide feel seconds
    // slow even with fast responses.
    let schedules_resource: Resource<Result<HashMap<String, Vec<ScheduleBlockInfo>>, String>> =
        use_resource(move || {
            let channels_ref = channels_resource.read().clone();
            let _refresh = refresh_counter(); // reactive dependency for periodic refresh
            async move {
                let mut all_schedules = HashMap::new();

                if let Some(Ok(channels)) = channels_ref.as_ref() {
                    let fetches = channels.iter().map(|ch| {
                        let id = ch.id.clone();
                        async move { (id.clone(), api::get_schedule(id).await) }
                    });
                    for (id, result) in futures::future::join_all(fetches).await {
                        match result {
                            Ok(blocks) => {
                                all_schedules.insert(id, blocks);
                            }
                            Err(e) => {
                                tracing::warn!("Failed to fetch schedule for {}: {}", id, e);
                            }
                        }
                    }
                }

                Ok(all_schedules)
            }
        });

    // Tick every second so progress bar advances in real time
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move {
        loop {
            platform::sleep_secs(1).await;
            tick.set(tick() + 1);
        }
    });

    // #123: slower 5 s tick that refetches the current program. The 1 s tick
    // above advances the progress bar but does NOT refetch playback data, so
    // when a show ends the bar pinned at 100% (elapsed grows past duration,
    // position = elapsed.min(duration)) and the title went stale until the
    // channel was switched. Reading this signal inside the resource closure
    // subscribes it (a raw tick()/5 would not — Dioxus tracks the signal, not
    // the value), matching the shell header's own 5 s playback poll.
    let mut playback_tick = use_signal(|| 0u32);
    use_future(move || async move {
        loop {
            platform::sleep_secs(5).await;
            playback_tick.set(playback_tick() + 1);
        }
    });

    // Get selected channel playback state
    let playback_resource = use_resource(move || {
        let channel_id = selected_channel.read().clone();
        let _rollover = playback_tick(); // #123: refetch as programs roll over
        async move {
            if let Some(id) = channel_id {
                match get_current_playback(id.clone()).await {
                    Ok(state) => Ok((id, state)),
                    Err(e) => {
                        tracing::warn!("Failed to fetch playback for {}: {}", id, e);
                        Err(e.to_string())
                    }
                }
            } else {
                Err("No channel selected".to_string())
            }
        }
    });

    // Look up channel name from selected ID
    let selected_channel_name = {
        let sel_id = selected_channel.read().clone();
        let channels_ref = channels_resource.read();
        match (&sel_id, channels_ref.as_ref()) {
            (Some(id), Some(Ok(channels))) => channels
                .iter()
                .find(|c| c.id == *id)
                .map(|c| c.name.clone()),
            _ => None,
        }
    };

    rsx! {
        Layout {
            main {
                class: "guide",
                tabindex: "0",
                onkeydown: move |evt: KeyboardEvent| {
                    if evt.key() == Key::Character("t".to_string()) {
                        scale.set(scale().next());
                    }
                },

                // Upper Section: PIP + Status
                section {
                    class: "guide-upper",

                    // The guide's preview frame: the persistent player is
                    // positioned INTO this slot (same stream across pages).
                    div {
                        id: "player-slot",
                        class: "guide-player-slot",
                    }

                    {
                        let channels_ref = channels_resource.read();
                        let channel_count: usize = match channels_ref.as_ref() {
                            Some(Ok(channels)) => channels.len(),
                            _ => 0,
                        };

                        // Get real playback data if available
                        // tick dependency keeps progress advancing every second
                        let _tick = tick();
                        let (current_show, progress, time_info) = match playback_resource.read().as_ref() {
                            Some(Ok((_, playback))) => {
                                let show_name = playback.current_media.as_ref().map(|m| m.title.clone());
                                let now = Utc::now();
                                let elapsed = now
                                    .signed_duration_since(playback.block_start)
                                    .num_seconds()
                                    .max(0) as f64;
                                let position = elapsed.min(playback.duration_seconds);
                                let prog = if playback.duration_seconds > 0.0 {
                                    Some((position / playback.duration_seconds * 100.0).clamp(0.0, 100.0))
                                } else {
                                    Some(0.0)
                                };
                                let time = Some(format!("{} / {}",
                                    format_duration(position),
                                    format_duration(playback.duration_seconds)
                                ));
                                (show_name, prog, time)
                            }
                            _ => (None, None, None)
                        };

                        rsx! {
                            StatusFrame {
                                channel_count: channel_count,
                                selected_channel: selected_channel_name.clone(),
                                current_show: current_show,
                                progress: progress,
                                time_info: time_info,
                            }
                        }
                    }
                }

                // Lower Section: Schedule Grid
                section {
                    class: "guide-lower",

                    match channels_resource.read().as_ref() {
                        Some(Ok(channels)) => {
                            // Flatten all schedules into one list for the grid
                            let schedules_data = schedules_resource.read();
                            let all_blocks: Vec<ScheduleBlockInfo> = match schedules_data.as_ref() {
                                Some(Ok(scheds)) => scheds.values().flat_map(|v| v.clone()).collect(),
                                _ => Vec::new(),
                            };

                            rsx! {
                                GuideGrid {
                                    channels: family_filter(channels, kid().0),
                                    blocks: all_blocks,
                                    scale: *scale.read(),
                                    selected_channel: selected_channel.read().clone(),
                                    on_channel_select: move |id: String| {
                                        if shell.peek().channel.as_deref() != Some(id.as_str()) {
                                            shell.write().channel = Some(id);
                                        }
                                    },
                                    on_scale_toggle: move |_| scale.set(scale().next()),
                                }
                            }
                        },
                        Some(Err(_)) => rsx! {
                            div {
                                class: "error-message",
                                "Error loading channels. Is the backend running?"
                            }
                        },
                        None => rsx! {
                            div {
                                class: "loading",
                                "Loading channels..."
                            }
                        },
                    }
                }
            }
        }
    }
}

/// #153: run this pair's install script — the native client is not a browser
/// sandbox, so the button executes the same update pathway the web client can
/// only copy. On success the app restarts itself: the installer replaced the
/// binary on disk (fresh inode, so the running image is undisturbed), a
/// sanity run of the new binary confirms it executes, and after a short
/// countdown the app relaunches with its original arguments and exits.
#[cfg(not(target_arch = "wasm32"))]
fn run_self_update(mut status: Signal<String>, mut busy: Signal<bool>) {
    busy.set(true);
    status.set("updating…".to_string());
    // #148: stop playback first — on Windows the installer must replace a
    // bundled mpv.exe, and a playing mpv holds it as a running image.
    #[cfg(feature = "native-player")]
    if let Some(p) = GLOBAL_PLAYER.lock().unwrap().clone() {
        p.stop();
    }
    spawn(async move {
        let base = api::api_base_url();
        #[cfg(windows)]
        let out = tokio::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!("irm {base}/install.ps1 | iex"),
            ])
            .output()
            .await;
        #[cfg(not(windows))]
        let out = tokio::process::Command::new("sh")
            .args(["-c", &format!("curl -fsSL {base}/install.sh | sh")])
            .output()
            .await;
        match out {
            Ok(o) if o.status.success() => {
                let argv: Vec<String> = std::env::args().collect();
                // Confirm the just-installed binary actually executes
                // (--help exits 0) before promising a restart into it.
                let sane = match argv.first() {
                    Some(bin) => tokio::process::Command::new(bin)
                        .arg("--help")
                        .output()
                        .await
                        .map(|h| h.status.success())
                        .unwrap_or(false),
                    None => false,
                };
                if !sane {
                    busy.set(false);
                    status.set(
                        "updated, but the new build failed its sanity run: restart by hand"
                            .to_string(),
                    );
                    return;
                }
                status.set("Update successful".to_string());
                platform::sleep_secs(1).await;
                for n in [3u32, 2, 1] {
                    status.set(format!("Restarting in {n}..."));
                    platform::sleep_secs(1).await;
                }
                // Spawn the new build with the original arguments, then exit
                // this process. The path in argv[0] now resolves to the new
                // inode; the child survives the parent's exit. Launch-scoped
                // environment variables are stripped (#171): the child
                // inherits this process's whole environment, and an inherited
                // GDK_BACKEND pins the fresh GTK/WebKitGTK to a display
                // backend it did not choose (on Wayland: a grey window
                // repainting only under the pointer, then propagated through
                // every later self-update); the activation tokens are
                // single-use by definition. Stripped, GTK selects its backend
                // exactly as a fresh session launch does.
                let mut cmd = std::process::Command::new(&argv[0]);
                cmd.args(&argv[1..])
                    .env_remove("GDK_BACKEND")
                    .env_remove("XDG_ACTIVATION_TOKEN")
                    .env_remove("DESKTOP_STARTUP_ID");
                let _ = cmd.spawn();
                std::process::exit(0);
            }
            Ok(o) => {
                busy.set(false);
                let err = String::from_utf8_lossy(&o.stderr);
                status.set(format!(
                    "update failed: {}",
                    err.lines().last().unwrap_or("unknown error")
                ));
            }
            Err(e) => {
                busy.set(false);
                status.set(format!("update failed to start: {e}"));
            }
        }
    });
}

/// A copyable one-line installer hint: clicking the line copies it (modern
/// clipboard API where available; execCommand fallback for insecure origins,
/// where http LAN pages have no navigator.clipboard).
#[component]
pub fn InstallHint(label: String, line: String) -> Element {
    let mut copied = use_signal(|| false);
    let line_js = line.replace('\\', "\\\\").replace('\'', "\\'");
    rsx! {
        p { class: "install-hint",
            "{label}: "
            code {
                title: "Click to copy",
                style: "cursor: pointer;",
                onclick: move |_| {
                    document::eval(&format!(
                        "(function(t){{if(navigator.clipboard&&navigator.clipboard.writeText){{navigator.clipboard.writeText(t).catch(function(){{}});}}else{{var a=document.createElement('textarea');a.value=t;document.body.appendChild(a);a.select();try{{document.execCommand('copy');}}catch(e){{}}document.body.removeChild(a);}}}})('{line_js}')"
                    ));
                    copied.set(true);
                },
                "{line}"
            }
            if copied() {
                span { class: "copied-note", " copied" }
            }
        }
    }
}

/// Format duration in seconds to MM:SS
fn format_duration(seconds: f64) -> String {
    let total_secs = seconds as i64;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{:02}:{:02}", mins, secs)
}

/// Individual channel page
#[component]
pub fn Channel(id: String) -> Element {
    // Refresh counter for periodic playback updates
    let mut refresh_counter = use_signal(|| 0u32);

    // Tune the persistent (docked) player to this channel
    let mut shell = use_context::<Signal<ShellPlayerState>>();
    use_effect({
        let id = id.clone();
        move || {
            if shell.read().channel.as_deref() != Some(id.as_str()) {
                shell.write().channel = Some(id.clone());
            }
        }
    });

    // Auto-refresh playback state every 15 seconds
    // use_future is lifecycle-aware: cancelled when the component unmounts
    use_future(move || async move {
        loop {
            platform::sleep_secs(15).await;
            refresh_counter.set(refresh_counter() + 1);
        }
    });

    // Fetch channel info and schedule
    let channel_resource = use_resource({
        let id = id.clone();
        move || {
            let channel_id = id.clone();
            async move {
                let channel = api::get_channel(channel_id.clone()).await.ok()?;
                let schedule = api::get_schedule(channel_id.clone()).await.ok()?;
                Some((channel, schedule))
            }
        }
    });

    // Get playback state (refreshed periodically)
    let playback_resource = use_resource({
        let id = id.clone();
        move || {
            let channel_id = id.clone();
            let _refresh = refresh_counter(); // reactive dependency
            async move { get_current_playback(channel_id).await.ok() }
        }
    });

    rsx! {
        Layout {
            main {
                class: "channel",

                {
                    match channel_resource.read().as_ref() {
                        Some(Some((channel, schedule))) => {
                            let playback = playback_resource.read().clone().flatten();
                            rsx! {
                                ChannelContent {
                                    channel: channel.clone(),
                                    schedule: schedule.clone(),
                                    playback: playback,
                                }
                            }
                        }
                        _ => rsx! {
                            div {
                                class: "loading",
                                "Loading channel..."
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Channel content props
#[derive(PartialEq, Props, Clone)]
struct ChannelContentProps {
    channel: ChannelInfo,
    schedule: Vec<ScheduleBlockInfo>,
    playback: Option<PlaybackState>,
}

/// Channel content component
#[component]
fn ChannelContent(props: ChannelContentProps) -> Element {
    let channel = props.channel.clone();
    let schedule = props.schedule.clone();
    let playback = props.playback.clone();

    let channel_id = channel.id.clone();
    let channel_name = channel.name.clone();

    // Get current program name from playback
    let current_program = playback
        .as_ref()
        .and_then(|p| p.current_media.as_ref())
        .map(|m| m.title.clone())
        .unwrap_or_else(|| "No Program".to_string());

    rsx! {
        div {
            class: "channel-header",
            h2 { "{channel_name}" }
            span {
                class: "channel-id",
                "{channel_id}"
            }
        }

        div {
            class: "player-container",
            div {
                id: "player-slot",
                class: "channel-player-slot",
            }
            div {
                class: "now-playing-bar",
                span {
                    class: "label",
                    "Now Playing:"
                }
                span {
                    class: "title",
                    "{current_program}"
                }
            }
        }

        div {
            class: "channel-schedule",
            h3 { "Up Next" }
            div {
                class: "schedule-list",
                for block in schedule.iter().take(5) {
                    div {
                        class: "schedule-item",
                        span {
                            class: "schedule-time",
                            {fmt_local_hm(block.start_time)}
                        }
                        span {
                            class: "schedule-title",
                            "{block.title}"
                        }
                    }
                }
            }
        }
    }
}

/// Player page: a thin route — the persistent shell player goes FULL on
/// this route and hosts the video, selector, and controls itself. This page
/// only applies the optional ?channel= preselect (deep links from the queue
/// and the docked player's expand button).
#[component]
pub fn Player(channel: String) -> Element {
    let mut shell = use_context::<Signal<ShellPlayerState>>();
    // Apply the link's channel once per link (#238). The effect must not
    // subscribe to the shell: it would undo every change made with the
    // player's own dropdown.
    use_effect(use_reactive((&channel,), move |(channel,)| {
        if !channel.is_empty() && shell.peek().channel.as_deref() != Some(channel.as_str()) {
            shell.write().channel = Some(channel);
        }
    }));

    // The page's main frame — the persistent player fills this slot.
    rsx! {
        main {
            class: "player-page",
            div {
                id: "player-slot",
                class: "player-page-slot",
            }
        }
    }
}

/// #224: pause in typing before the library search runs, and the shortest
/// text it runs for without Enter.
const SEARCH_PAUSE_MS: u64 = 150;
const SEARCH_MIN_CHARS: usize = 2;

/// Ad-hoc playlist queue page: search the library, enqueue files, and watch
/// the queue play through the standard streaming path (fullscreen via Player).
#[component]
pub fn Queue() -> Element {
    let mut shell = use_context::<Signal<ShellPlayerState>>();
    let mut search = use_signal(String::new);
    let mut results = use_signal(Vec::<types::LibraryItemInfo>::new);
    let mut refresh = use_signal(|| 0u32);
    let mut status = use_signal(String::new);
    let mut search_status = use_signal(String::new);
    let mut searching = use_signal(|| false);
    // uid of the pending item currently being dragged (for reorder), and
    // the row currently hovered as its drop position. Reorder is driven by
    // pointer events, not HTML5 drag-and-drop: embedded webviews (WebKitGTK
    // especially) never deliver the HTML5 drag events, so the handles were
    // inert in the native app (#206). Pointer events behave identically in
    // every engine.
    let mut dragged = use_signal(|| Option::<u64>::None);
    let mut drop_target = use_signal(|| Option::<u64>::None);

    // #205: the actual playhead for the now-playing row. The server's
    // offset_seconds is a wall-clock tune-in estimate (it counts through
    // pauses and ignores seeks, since the queue playhead is client-owned);
    // the row shows the player's truth while THIS client plays the queue,
    // and duration-only otherwise.
    let shell_state = use_context::<Signal<ShellPlayerState>>();
    let mut live_pos = use_signal(|| Option::<i64>::None);
    use_future(move || async move {
        loop {
            let playing_queue = shell_state.read().channel.as_deref() == Some("queue");
            let pos: Option<i64> = if !playing_queue {
                None
            } else {
                #[cfg(all(feature = "desktop", native_surface))]
                {
                    if crate::player::native::suspended() {
                        None
                    } else {
                        Some(crate::player::native::position_secs() as i64)
                    }
                }
                #[cfg(not(all(feature = "desktop", native_surface)))]
                {
                    // Web (and plain desktop): the video element owns the
                    // playhead; read it once per tick. Paused shows a frozen
                    // position, which is the point.
                    let mut ev = document::eval(&format!(
                        "var v=document.getElementById('{}'); dioxus.send((v&&v._channelId==='queue')?v.currentTime:null);",
                        crate::frontend::components::shell_player::SHELL_VIDEO_ID
                    ));
                    ev.recv::<serde_json::Value>()
                        .await
                        .ok()
                        .and_then(|v| v.as_f64())
                        .map(|f| f as i64)
                }
            };
            if *live_pos.peek() != pos {
                live_pos.set(pos);
            }
            platform::sleep_secs(1).await;
        }
    });
    // Picker mode: false = browse the server media dirs (default), true = search
    let mut show_search = use_signal(|| false);
    // Current directory in the file browser (None = the media roots)
    let mut browse_path = use_signal(|| Option::<String>::None);
    // #107: per-directory scroll memory — going back up restores where
    // you were instead of dumping you at the top of a long listing.
    let mut browse_scroll = use_signal(HashMap::<String, f64>::new);
    // Selected file paths (multi-select across directories). A Vec, not a
    // HashSet: iteration order IS the enqueue order the user sees, and a
    // set handed the server an arbitrary shuffle of their click sequence.
    let mut selected = use_signal(Vec::<String>::new);
    // File-list sort order (dirs always first, name-sorted)
    let mut sort_mode = use_signal(|| BrowseSort::Name);

    let browse_res = use_resource(move || {
        let p = browse_path.read().clone();
        async move { api::browse(p).await.ok().unwrap_or_default() }
    });

    // #107: after the listing for the current path renders, restore its
    // remembered scroll offset (rAF so the rows exist before we scroll).
    use_effect(move || {
        let loaded = browse_res.read().as_ref().is_some();
        let key = browse_path.read().clone().unwrap_or_default();
        if loaded {
            if let Some(v) = browse_scroll.peek().get(&key).copied() {
                document::eval(&format!(
                    "requestAnimationFrame(function(){{var el=document.getElementById('queue-browse-list'); if(el){{el.scrollTop={};}}}});",
                    v
                ));
            }
        }
    });

    let add_selected = move || {
        let paths: Vec<String> = selected.read().clone();
        if paths.is_empty() {
            return;
        }
        spawn(async move {
            match api::enqueue_files(paths).await {
                Ok((n, f)) => status.set(format!(
                    "Added {} file(s){}",
                    n,
                    if f > 0 {
                        format!(", {} skipped", f)
                    } else {
                        String::new()
                    }
                )),
                Err(e) => status.set(format!("Add failed: {}", e)),
            }
            selected.write().clear();
            refresh.set(refresh() + 1);
        });
    };

    // Poll the queue every 3s so "now playing" and the list stay live
    use_future(move || async move {
        loop {
            platform::sleep_secs(3).await;
            refresh.set(refresh() + 1);
        }
    });

    // #62: the queue page pins the persistent preview to the queue channel —
    // harmless now that the queue builds paused (tuning shows standby, not
    // mid-video), and it removes the "pick Playlist Queue in the dropdown
    // before Start does anything visible" dance.
    // #120: which queue this page shows follows the device's session, and
    // the player waits for it: tuned earlier, it would open the queue that
    // everyone shares.
    let mut session = use_context::<Signal<QueueSession>>();
    let crew = use_context::<Signal<SessionCrew>>();
    use_effect(move || {
        if session.read().ready && shell.peek().channel.as_deref() != Some("queue") {
            shell.write().channel = Some("queue".to_string());
        }
    });
    let queue_resource = use_resource(move || {
        let _ = refresh();
        let ready = session.read().ready;
        let _ = session.read().own;
        async move {
            if ready {
                api::get_queue().await.ok().unwrap_or_default()
            } else {
                Default::default()
            }
        }
    });

    // Emptying the queue must empty the player. A killed stream closes the
    // TCP body mid-flight, which the browser treats as a STALL, not `ended`
    // — no reload fires and the last decoded frame sits there indefinitely
    // (field finding on de566e1d). When the queue reports empty while the
    // preview is tuned to it, kick one reload: the 404 → error-streak →
    // standby path takes over, and the same retry self-heals into playback
    // when the queue refills and starts.
    let mut kicked_empty = use_signal(|| false);
    use_effect(move || {
        let empty = queue_resource
            .read()
            .as_ref()
            .map(|q| q.current.is_none() && q.items.is_empty())
            .unwrap_or(false);
        let tuned = shell.peek().channel.as_deref() == Some("queue");
        if empty && tuned && !*kicked_empty.peek() {
            kicked_empty.set(true);
            let js = format!(
                "(function(){{var v=document.getElementById('{}');                 if(v&&v._reload){{v._reload('{}/api/stream/queue?r='+Date.now());}}}})()",
                crate::frontend::components::shell_player::SHELL_VIDEO_ID,
                api::api_base_url()
            );
            document::eval(&js);
        } else if !empty && *kicked_empty.peek() {
            kicked_empty.set(false);
        }
    });

    // #224: a pause in typing runs the search, Enter or the button runs it
    // at once, and an answer shows only while the box still holds the text
    // it was asked for.
    let run_search = move |pause_ms: u64| {
        let q = search.peek().trim().to_string();
        spawn(async move {
            if pause_ms > 0 {
                platform::sleep_millis(pause_ms).await;
                if search.peek().trim() != q.as_str() {
                    return;
                }
            }
            if q.is_empty() || (pause_ms > 0 && q.chars().count() < SEARCH_MIN_CHARS) {
                searching.set(false);
                results.write().clear();
                search_status.set(String::new());
                return;
            }
            searching.set(true);
            let outcome = api::search_library(q.clone()).await;
            if search.peek().trim() != q.as_str() {
                return;
            }
            searching.set(false);
            match outcome {
                Ok((items, total)) => {
                    search_status.set(if total > items.len() {
                        format!("{} of {} results", items.len(), total)
                    } else {
                        format!("{} result(s)", items.len())
                    });
                    results.set(items);
                }
                Err(e) => search_status.set(format!("Search failed: {}", e)),
            }
        });
    };

    // #120: who drives the queue this page shows. On a queue that another
    // device drives, this one follows.
    let on_session = session.read().session_id();
    let own_id = session.read().client.clone();
    let following = on_session.is_some()
        && queue_resource
            .read()
            .as_ref()
            .is_some_and(|q| !api::drives(q));
    let driver_label = queue_resource
        .read()
        .as_ref()
        .and_then(|q| q.driver_name.clone())
        .unwrap_or_else(|| "Another device".to_string());
    let company: Vec<QueueMember> = queue_resource
        .read()
        .as_ref()
        .map(|q| {
            q.members
                .iter()
                .filter(|m| m.client != own_id)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let others: Vec<api::SessionInfo> = crew
        .read()
        .sessions
        .iter()
        .filter(|s| s.id != "everyone" && s.id != own_id)
        .cloned()
        .collect();

    rsx! {
        Layout {
            main {
                class: if following { "queue-page queue-following" } else { "queue-page" },

                div {
                    class: "queue-header",
                    h2 { "Playlist Queue" }
                    // #164: no preview/fullscreen buttons; the page auto-tunes
                    // the persistent player into its slot, and fullscreen is an
                    // in-player control on both clients.
                }
                // #120: on a queue that another device drives, this page
                // says so, and its controls are off.
                if following {
                    div {
                        class: "queue-following-note",
                        "{driver_label} drives this queue. This device follows along: it plays what plays there, and its controls are off until it is handed control."
                    }
                } else if !company.is_empty() {
                    div {
                        class: "queue-following-note",
                        "This device drives this queue. Also here: "
                        for member in company.iter().cloned() {
                            span {
                                class: "queue-member",
                                "{member.nickname} "
                                button {
                                    class: "btn btn-small btn-ghost",
                                    title: "Let this device drive: it then controls playback and the list, and this one follows",
                                    onclick: move |_| {
                                        let to = member.client.clone();
                                        spawn(async move {
                                            let _ = api::hand_off(&to).await;
                                        });
                                    },
                                    "Give control"
                                }
                            }
                        }
                    }
                }
                // #120: whose queue this is. Each device has its own, and the
                // one that every device shares is a choice away.
                if session.read().ready && !session.read().client.is_empty() {
                    div {
                        class: "queue-session",
                        label { title: "Each device has a queue of its own. Everyone is one queue that all devices share.", "Queue" }
                        select {
                            title: "Each device has a queue of its own. Everyone is one queue that all devices share.",
                            onchange: move |e| {
                                let picked = e.value();
                                let mut next = session.read().clone();
                                match picked.as_str() {
                                    "own" | "everyone" => {
                                        next.own = picked == "own";
                                        next.joined = None;
                                        // Only this much is kept on the device: joining
                                        // another device's queue ends with the page.
                                        document::eval(&format!(
                                            "window.localStorage.setItem('whatson-queue-session','{picked}')"
                                        ));
                                    }
                                    other => next.joined = Some(other.to_string()),
                                }
                                apply_queue_session(&next);
                                session.set(next);
                                refresh.set(refresh() + 1);
                                // The player follows to the other queue, where
                                // its first item stands.
                                spawn(async move {
                                    reload_queue_player().await;
                                });
                            },
                            option { value: "own", selected: session.read().picked() == "own", "{session.read().nickname}'s queue (this device)" }
                            option { value: "everyone", selected: session.read().picked() == "everyone", "Everyone" }
                            // Other devices' queues. A native client lists none yet:
                            // its player does not follow a driver's position.
                            if !cfg!(feature = "native-player") {
                                for other in others.iter().cloned() {
                                    option {
                                        value: "{other.id}",
                                        selected: session.read().picked() == other.id,
                                        "{other.name}"
                                    }
                                }
                            }
                        }
                        label { title: "How this device's queue is named", "This device" }
                        components::TypedField {
                            title: "How this device's queue is named",
                            model: session.read().nickname.clone(),
                            read: move |text: String| (nickname_from(&text, &session.peek().client), true),
                            on_edit: move |text: String| {
                                let mut next = session.read().clone();
                                let nickname = nickname_from(&text, &next.client);
                                next.nickname = nickname.clone();
                                let escaped = nickname.replace('\\', "\\\\").replace('\'', "\\'");
                                document::eval(&format!(
                                    "window.localStorage.setItem('whatson-nickname','{escaped}')"
                                ));
                                let client = next.client.clone();
                                session.set(next);
                                spawn(async move {
                                    let _ = api::open_session(&client, &nickname).await;
                                });
                            },
                        }
                    }
                }
                p {
                    class: "queue-note",
                    "Build an ad-hoc playlist — browse the server's media folders (multi-select) or search the index. It plays in order under the “Playlist Queue” channel and clears when the server restarts."
                }

                div {
                    class: "queue-layout",

                    // ── Picker ─────────────────────────────────────────
                    section {
                        class: "queue-picker",
                        div {
                            class: "picker-tabs",
                            button {
                                class: if !show_search() { "picker-tab active" } else { "picker-tab" },
                                onclick: move |_| show_search.set(false),
                                "📁 Browse files"
                            }
                            button {
                                class: if show_search() { "picker-tab active" } else { "picker-tab" },
                                onclick: move |_| show_search.set(true),
                                "🔎 Search library"
                            }
                        }

                        if show_search() {
                            div {
                                class: "queue-search",
                                input {
                                    r#type: "text",
                                    placeholder: "Search title or path…",
                                    value: "{search}",
                                    oninput: move |e| {
                                        search.set(e.value());
                                        run_search(SEARCH_PAUSE_MS);
                                    },
                                    onkeydown: move |e| if e.key() == Key::Enter { run_search(0) },
                                }
                                button { class: "btn btn-small", onclick: move |_| run_search(0), "Search" }
                            }
                            div {
                                class: "queue-status queue-search-status",
                                role: "status",
                                span { "{search_status}" }
                                if searching() {
                                    span {
                                        class: "search-busy",
                                        span { class: "search-spinner", "aria-hidden": "true" }
                                        "Searching…"
                                    }
                                }
                            }
                            div {
                                class: "queue-results",
                                for item in results.read().iter().cloned() {
                                    div {
                                        class: "queue-result-row",
                                        key: "{item.id}",
                                        div {
                                            class: "queue-result-title",
                                            title: "{item.path}",
                                            "{item.title}"
                                        }
                                        span { class: "queue-dur", "{format_hms(item.duration_seconds)}" }
                                        button {
                                            class: "btn btn-small",
                                            onclick: move |_| {
                                                let id = item.id.clone();
                                                spawn(async move {
                                                    let _ = api::enqueue_media(id).await;
                                                    refresh.set(refresh() + 1);
                                                });
                                            },
                                            "Add"
                                        }
                                    }
                                }
                            }
                        } else {
                            match browse_res.read().as_ref() {
                                Some(data) => {
                                    let parent = data.parent.clone();
                                    let at_root = data.path.is_none();
                                    let here = data.path.clone().unwrap_or_else(|| "Media roots".to_string());
                                    let mut entries = data.entries.clone();
                                    sort_browse_entries(&mut entries, sort_mode());
                                    // Display-ordered file paths — Select all appends
                                    // exactly these, minus what's already selected.
                                    let visible: Vec<String> = entries
                                        .iter()
                                        .filter(|e| !e.is_dir)
                                        .map(|e| e.path.clone())
                                        .collect();
                                    let all_selected = {
                                        let sel = selected.read();
                                        visible.iter().all(|p| sel.contains(p))
                                    };
                                    let sel_count = selected.read().len();
                                    rsx! {
                                        div {
                                            class: "browse-bar",
                                            button {
                                                class: "btn btn-small",
                                                disabled: at_root,
                                                onclick: move |_| {
                                                    let go = parent.clone();
                                                    let cur = browse_path.peek().clone().unwrap_or_default();
                                                    spawn(async move {
                                                        let mut ev = document::eval(
                                                            "var el=document.getElementById('queue-browse-list'); dioxus.send(el?el.scrollTop:0);",
                                                        );
                                                        if let Ok(v) = ev.recv::<f64>().await {
                                                            browse_scroll.write().insert(cur, v);
                                                        }
                                                        browse_path.set(go);
                                                    });
                                                },
                                                "⬆ Up"
                                            }
                                            span { class: "browse-path", title: "{here}", "{here}" }
                                            select {
                                                class: "browse-sort",
                                                title: "Sort files",
                                                onchange: move |e| sort_mode.set(BrowseSort::from_key(&e.value())),
                                                for (key, label) in BrowseSort::OPTIONS {
                                                    option {
                                                        value: "{key}",
                                                        selected: sort_mode() == BrowseSort::from_key(key),
                                                        "{label}"
                                                    }
                                                }
                                            }
                                        }
                                        span { class: "queue-status", "{status}" }
                                        div {
                                            id: "queue-browse-list",
                                            class: "browse-list",
                                            if entries.is_empty() {
                                                p { class: "queue-empty", "Empty folder." }
                                            }
                                            for entry in entries.into_iter() {
                                                if entry.is_dir {
                                                    {
                                                        let go = entry.path.clone();
                                                        rsx! {
                                                            div {
                                                                class: "browse-row browse-dir",
                                                                key: "{entry.path}",
                                                                onclick: move |_| {
                                                                    let go = Some(go.clone());
                                                                    let cur = browse_path.peek().clone().unwrap_or_default();
                                                                    spawn(async move {
                                                                        let mut ev = document::eval(
                                                                            "var el=document.getElementById('queue-browse-list'); dioxus.send(el?el.scrollTop:0);",
                                                                        );
                                                                        if let Ok(v) = ev.recv::<f64>().await {
                                                                            browse_scroll.write().insert(cur, v);
                                                                        }
                                                                        browse_path.set(go);
                                                                    });
                                                                },
                                                                span { class: "browse-icon", "📁" }
                                                                div { class: "browse-name", "{entry.name}" }
                                                                if let Some(d) = fmt_mtime_date(entry.mtime) {
                                                                    span { class: "browse-date", "{d}" }
                                                                }
                                                                span { class: "browse-chevron", "›" }
                                                            }
                                                        }
                                                    }
                                                } else {
                                                    {
                                                        let p = entry.path.clone();
                                                        // Position in the selection = position in the queue;
                                                        // surfacing the number makes click-order semantics
                                                        // self-evident (field feedback on #42).
                                                        let sel_pos = selected.read().iter().position(|x| x == &p);
                                                        let is_sel = sel_pos.is_some();
                                                        // Badge = the position this file will take when
                                                        // added: selection ordinal offset by what the
                                                        // queue already holds (playing + pending). The
                                                        // queue poll is reactive, so these renumber live
                                                        // as the queue grows or drains.
                                                        let sel_ord = sel_pos.map(|i| {
                                                            let qlen = queue_resource
                                                                .read()
                                                                .as_ref()
                                                                .map(|q| q.items.len() + usize::from(q.current.is_some()))
                                                                .unwrap_or(0);
                                                            i + 1 + qlen
                                                        });
                                                        rsx! {
                                                            div {
                                                                class: if is_sel { "browse-row browse-file selected" } else { "browse-row browse-file" },
                                                                key: "{entry.path}",
                                                                onclick: move |_| {
                                                                    let mut s = selected.write();
                                                                    toggle_selection(&mut s, &p);
                                                                },
                                                                if let Some(o) = sel_ord {
                                                                    span { class: "browse-check browse-order", "{o}" }
                                                                } else {
                                                                    span { class: "browse-check", "☐" }
                                                                }
                                                                span { class: "browse-icon", "🎬" }
                                                                div { class: "browse-name", "{entry.name}" }
                                                                if let Some(d) = fmt_mtime_date(entry.mtime) {
                                                                    span { class: "browse-date", "{d}" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        div {
                                            class: "browse-actions",
                                            button {
                                                class: "btn btn-small",
                                                disabled: visible.is_empty(),
                                                title: "Selects every unselected file here in displayed order; when all are selected, deselects them — other folders' selections keep their order",
                                                onclick: move |_| {
                                                    let mut s = selected.write();
                                                    if all_selected {
                                                        deselect_all(&mut s, &visible);
                                                    } else {
                                                        select_all(&mut s, &visible);
                                                    }
                                                },
                                                if all_selected && !visible.is_empty() { "☐ Deselect all" } else { "☑ Select all" }
                                            }
                                            button {
                                                class: "btn btn-small",
                                                disabled: sel_count == 0,
                                                title: "Files enqueue in the order you selected them — each number is the queue position it will take",
                                                onclick: move |_| add_selected(),
                                                "➕ Add {sel_count} selected"
                                            }
                                            if sel_count > 0 {
                                                button {
                                                    class: "btn btn-small btn-ghost",
                                                    onclick: move |_| selected.write().clear(),
                                                    "Clear"
                                                }
                                            }
                                        }
                                    }
                                }
                                None => rsx! { p { class: "loading", "Loading…" } },
                            }
                        }
                    }

                    // ── Current queue ──────────────────────────────────
                    section {
                        class: "queue-current",
                        // Drag-state safety: a release that misses every row,
                        // or the pointer leaving the section mid-drag, clears
                        // the drag instead of leaving it armed. Row handlers
                        // run first (target phase), so a real drop commits
                        // before this bubble-phase clear.
                        onpointerup: move |_| {
                            dragged.set(None);
                            drop_target.set(None);
                        },
                        onpointerleave: move |_| {
                            dragged.set(None);
                            drop_target.set(None);
                        },

                        // Preview frame: the persistent player slots in here
                        // while building the queue.
                        div {
                            id: "player-slot",
                            class: "queue-player-slot",
                        }

                        h3 { "Up next" }
                        match queue_resource.read().as_ref() {
                            Some(q) => {
                                let has_current = q.current.is_some();
                                let playing = q.playing;
                                let startable = has_current || !q.items.is_empty();
                                let pending_uids: Vec<u64> = q.items.iter().map(|i| i.uid).collect();
                                rsx! {
                                    // The queue builds paused (#59): nothing plays or
                                    // is consumed until Start anchors the clock — item
                                    // 1 from 0:00, however long the list took to build.
                                    // #144: Start only. Once playing, pause
                                    // lives in the player itself (video
                                    // controls / OSC); the old Pause/Resume
                                    // face duplicated it and did nothing on
                                    // the native surface.
                                    if startable && !playing {
                                        div {
                                            class: "queue-transport",
                                            button {
                                                class: "btn btn-small btn-primary",
                                                onclick: move |_| {
                                                    // Belt: Start implies watching — ensure the
                                                    // preview is tuned to the queue.
                                                    if shell.peek().channel.as_deref() != Some("queue") {
                                                        shell.write().channel = Some("queue".to_string());
                                                    }
                                                    spawn(async move {
                                                        let _ = api::queue_set_playing(true).await;
                                                        refresh.set(refresh() + 1);
                                                        // #83: kick the player NOW — the standby retry
                                                        // loop only polls every 5 s. #73: sessions are
                                                        // explicit — open at 0.
                                                        document::eval(&format!(
                                                            "(function(){{var v=document.getElementById('{}'); if(v&&v._reload){{v._vodOffset=0;v._reload('{}/api/stream/queue?r='+Date.now()+'&start=0');}}}})()",
                                                            crate::frontend::components::shell_player::SHELL_VIDEO_ID,
                                                            api::api_base_url(),
                                                        ));
                                                    });
                                                },
                                                "▶ Start"
                                            }
                                            if !has_current {
                                                span { class: "queue-status", "Building — nothing plays until you press Start" }
                                            }
                                        }
                                    }
                                    if let Some(cur) = q.current.clone() {
                                        div {
                                            class: "queue-now-playing",
                                            span { class: "queue-pos", "1" }
                                            span { class: "np-label", "NOW PLAYING" }
                                            div { class: "np-title", "{cur.title}" }
                                            span {
                                                class: "np-time",
                                                if let Some(p) = live_pos() {
                                                    "{format_hms(p)} / {format_hms(cur.duration_seconds)}"
                                                } else {
                                                    "{format_hms(cur.duration_seconds)}"
                                                }
                                            }
                                            button {
                                                class: "btn btn-small btn-danger",
                                                onclick: move |_| {
                                                    let uid = cur.uid;
                                                    spawn(async move {
                                                        let _ = api::remove_queued(uid).await;
                                                        refresh.set(refresh() + 1);
                                                        // #73/#39: deterministic skip — the head
                                                        // is gone server-side; open the next item
                                                        // at 0:00 now instead of waiting for the
                                                        // watchdog + retry cadence.
                                                        document::eval(&format!(
                                                            "(function(){{var v=document.getElementById('{}'); if(v&&v._reload&&v._channelId==='queue'){{v._vodOffset=0;v._reload('{}/api/stream/queue?r='+Date.now()+'&start=0');}}}})()",
                                                            crate::frontend::components::shell_player::SHELL_VIDEO_ID,
                                                            api::api_base_url(),
                                                        ));
                                                    });
                                                },
                                                "Skip"
                                            }
                                        }
                                    }
                                    // Numbering is continuous with the playing item: it
                                    // holds position 1, so four enqueued files read
                                    // 1(playing), 2, 3, 4 — not 1 + [1,2,3].
                                    for (qpos, entry) in q.items.iter().cloned().enumerate() {
                                        {
                                            let row_uid = entry.uid;
                                            // rsx format segments take idents only — compute the
                                            // continuous position (playing item = 1) out of band.
                                            let qnum = qpos + if has_current { 2 } else { 1 };
                                            let is_dragged = *dragged.read() == Some(row_uid);
                                            let is_target = !is_dragged
                                                && dragged.read().is_some()
                                                && *drop_target.read() == Some(row_uid);
                                            let pending = pending_uids.clone();
                                            rsx! {
                                                div {
                                                    class: if is_dragged { "queue-item-row dragging" } else if is_target { "queue-item-row drop-target" } else { "queue-item-row" },
                                                    key: "{entry.uid}",
                                                    // While a drag is live, hovering a row marks it
                                                    // as the drop position (insert before this row).
                                                    onpointerenter: move |_| {
                                                        if dragged.read().is_some() {
                                                            drop_target.set(Some(row_uid));
                                                        }
                                                    },
                                                    // Release over a row commits the reorder there.
                                                    onpointerup: move |_| {
                                                        let src = *dragged.read();
                                                        dragged.set(None);
                                                        drop_target.set(None);
                                                        if let Some(src) = src {
                                                            if src != row_uid {
                                                                let mut order: Vec<u64> =
                                                                    pending.iter().cloned().filter(|u| *u != src).collect();
                                                                let idx = order.iter().position(|u| *u == row_uid).unwrap_or(order.len());
                                                                order.insert(idx, src);
                                                                spawn(async move {
                                                                    let _ = api::reorder_queue(order).await;
                                                                    refresh.set(refresh() + 1);
                                                                });
                                                            }
                                                        }
                                                    },
                                                    span {
                                                        class: "drag-handle",
                                                        onpointerdown: move |e| {
                                                            e.prevent_default();
                                                            dragged.set(Some(row_uid));
                                                        },
                                                        "⠿"
                                                    }
                                                    // Same ordinal language as the picker badges: the
                                                    // number a file wore at selection is the position
                                                    // it holds here.
                                                    span { class: "queue-pos", "{qnum}" }
                                                    div { class: "queue-item-title", "{entry.title}" }
                                                    span { class: "queue-dur", "{format_hms(entry.duration_seconds)}" }
                                                    button {
                                                        class: "btn btn-small btn-danger",
                                                        onclick: move |_| {
                                                            spawn(async move {
                                                                let _ = api::remove_queued(row_uid).await;
                                                                refresh.set(refresh() + 1);
                                                            });
                                                        },
                                                        "Remove"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if !has_current {
                                        p { class: "queue-empty", "Queue is empty — add something from the library." }
                                    }
                                }
                            }
                            None => rsx! { p { class: "loading", "Loading queue…" } },
                        }
                    }
                }
            }
        }
    }
}

/// The viewer's UTC offset in minutes. In the browser this comes STRAIGHT
/// from JS `Date.getTimezoneOffset()` (which reports minutes *behind* UTC,
/// hence the negation) — no reliance on chrono's wasm timezone bridge.
#[cfg(target_arch = "wasm32")]
pub(crate) fn local_offset_minutes() -> i32 {
    -(js_sys::Date::new_0().get_timezone_offset() as i32)
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn local_offset_minutes() -> i32 {
    use chrono::Offset;
    chrono::Local::now().offset().fix().local_minus_utc() / 60
}

/// 12-hour wall-clock with a single-letter meridiem: 2:51p, 11:05a.
pub fn fmt_12h(hour24: u32, minute: u32) -> String {
    let (m, h) = if hour24 >= 12 {
        ('p', hour24 - 12)
    } else {
        ('a', hour24)
    };
    let h = if h == 0 { 12 } else { h };
    format!("{}:{:02}{}", h, minute, m)
}

/// Format a UTC timestamp as the VIEWER's local wall clock (12-hour, 2:51p).
pub fn fmt_local_hm(t: chrono::DateTime<Utc>) -> String {
    use chrono::Timelike;
    let local = t + chrono::Duration::minutes(local_offset_minutes() as i64);
    fmt_12h(local.hour(), local.minute())
}

/// Like [`fmt_local_hm`], but local midnight gains its weekday ("Tue 12:00a")
/// so the repeated midnight ticks on a 24 h/48 h guide span disambiguate.
pub fn fmt_local_hm_day(t: chrono::DateTime<Utc>) -> String {
    use chrono::{Datelike, Timelike};
    let local = t + chrono::Duration::minutes(local_offset_minutes() as i64);
    if local.hour() == 0 && local.minute() == 0 {
        format!("{} {}", local.weekday(), fmt_12h(0, 0))
    } else {
        fmt_local_hm(t)
    }
}

/// File-list sort orders for the queue page's browser.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BrowseSort {
    Name,
    Newest,
    Oldest,
    Largest,
}

impl BrowseSort {
    pub(crate) const OPTIONS: [(&'static str, &'static str); 4] = [
        ("name", "Name"),
        ("newest", "Newest first"),
        ("oldest", "Oldest first"),
        ("largest", "Largest first"),
    ];

    pub(crate) fn from_key(k: &str) -> Self {
        match k {
            "newest" => BrowseSort::Newest,
            "oldest" => BrowseSort::Oldest,
            "largest" => BrowseSort::Largest,
            _ => BrowseSort::Name,
        }
    }
}

/// Directories always lead, but the chosen sort applies WITHIN each group —
/// the library is directory-shaped at every level, so a "Newest first" that
/// skipped dirs did nothing exactly where new media lands. Size sort falls
/// back to name for dirs (no meaningful size). Missing metadata sinks to the
/// end of its ordering rather than interleaving arbitrarily.
pub(crate) fn sort_browse_entries(entries: &mut [types::BrowseEntryInfo], mode: BrowseSort) {
    use std::cmp::Ordering;
    let by_name = |a: &types::BrowseEntryInfo, b: &types::BrowseEntryInfo| -> Ordering {
        a.name.to_lowercase().cmp(&b.name.to_lowercase())
    };
    entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => match mode {
            BrowseSort::Name => by_name(a, b),
            BrowseSort::Newest => b.mtime.cmp(&a.mtime).then_with(|| by_name(a, b)),
            BrowseSort::Oldest => match (a.mtime, b.mtime) {
                (Some(x), Some(y)) => x.cmp(&y).then_with(|| by_name(a, b)),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => by_name(a, b),
            },
            BrowseSort::Largest => b.size_bytes.cmp(&a.size_bytes).then_with(|| by_name(a, b)),
        },
    });
}

/// Toggle a path in the ordered multi-select: absent → appended (click order
/// is enqueue order), present → removed, later picks keeping their sequence.
pub(crate) fn toggle_selection(list: &mut Vec<String>, path: &str) {
    if let Some(i) = list.iter().position(|x| x == path) {
        list.remove(i);
    } else {
        list.push(path.to_string());
    }
}

/// Select-all with order-preserving semantics: append every `visible` path
/// not already selected, in the given (display) order. Existing selections
/// keep their positions and numbering; navigating elsewhere and selecting
/// all again continues the sequence; repeat invocations are idempotent.
pub(crate) fn select_all(list: &mut Vec<String>, visible: &[String]) {
    for p in visible {
        if !list.iter().any(|x| x == p) {
            list.push(p.clone());
        }
    }
}

/// Inverse for the toggle state: when everything visible is already selected,
/// the same button deselects the current folder's files — selections made in
/// OTHER folders are untouched and keep their relative order (ordinals
/// renumber contiguously).
pub(crate) fn deselect_all(list: &mut Vec<String>, visible: &[String]) {
    list.retain(|x| !visible.iter().any(|v| v == x));
}

/// Compact YYYY-MM-DD for a Unix mtime, in the viewer's local day.
fn fmt_mtime_date(mtime: Option<u64>) -> Option<String> {
    let t = chrono::DateTime::from_timestamp(mtime? as i64, 0)?;
    let local = t + chrono::Duration::minutes(local_offset_minutes() as i64);
    Some(local.format("%Y-%m-%d").to_string())
}

/// Format seconds as H:MM:SS or M:SS
fn format_hms(total: i64) -> String {
    let total = total.max(0);
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{}:{:02}:{:02}", h, m, s)
    } else {
        format!("{}:{:02}", m, s)
    }
}

/// Channel builder: edit the live configuration from the GUI. Loads the
/// typed config, edits round-trip through serde (fields the UI doesn't
/// surface pass through untouched), validates server-side, saves with backup,
/// and applies via the viewer-guarded restart.
#[component]
pub fn Config() -> Element {
    use crate::core::channel::{Channel as CoreChannel, ScheduleTemplate};
    use crate::core::config::AppConfig as CoreConfig;
    use crate::core::media::MediaSource;
    use crate::core::types::ChannelId;

    let mut cfg = use_signal(|| Option::<CoreConfig>::None);
    // #316: the configuration as the server has it saved. Edits are measured
    // against it, and Discard goes back to it.
    let mut baseline = use_signal(|| Option::<CoreConfig>::None);
    // #316: the saved file differs from what the server runs.
    let mut pending = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut status = use_signal(String::new);
    let mut issues = use_signal(Vec::<String>::new);
    let mut preview = use_signal(String::new);
    let mut preview_slug = use_signal(String::new);
    // #63: the app-level draft — edits mirror into it (effect below), and a
    // remount picks it up instead of the saved file, so navigating away
    // never loses work.
    let mut draft = use_context::<Signal<ConfigDraft>>();
    let draft_at_mount = use_hook(|| draft.peek().0.clone());

    use_future(move || {
        let draft_at_mount = draft_at_mount.clone();
        async move {
            // #208: a short retry so a load that lands in a service-restart
            // window (an apply from another page, a deploy) recovers by
            // itself instead of stranding the page on a one-shot failure.
            let mut last_err = String::new();
            for attempt in 0..4 {
                if attempt > 0 {
                    platform::sleep_secs(2).await;
                }
                match api::get_saved_config().await {
                    Ok((saved, waiting)) => {
                        pending.set(waiting);
                        cfg.set(Some(draft_at_mount.unwrap_or_else(|| saved.clone())));
                        baseline.set(Some(saved));
                        return;
                    }
                    Err(e) => last_err = e.to_string(),
                }
            }
            status.set(format!("Failed to load config: {}", last_err));
        }
    });

    let dirty = use_memo(move || config_differs(cfg.read().as_ref(), baseline.read().as_ref()));

    // Mirror edits into the app-level draft (cfg is page-local state). Before
    // the saved file has loaded there is nothing to compare, so the draft
    // from an earlier visit is left alone.
    use_effect(move || {
        if baseline.read().is_none() {
            return;
        }
        let edited = if dirty() { cfg.read().clone() } else { None };
        draft.set(ConfigDraft(edited));
    });

    let state_text = if busy() {
        "Working…"
    } else if dirty() {
        "Changes not applied"
    } else if pending() {
        "Saved, waiting for a restart"
    } else {
        "No changes"
    };

    rsx! {
        Layout {
            main {
                class: "config config-builder",

                div {
                    class: "builder-toolbar",
                    h2 { "Channel Builder" }
                    // #316: the one button. It checks, saves and restarts.
                    button {
                        class: "btn btn-small btn-primary",
                        disabled: busy() || !(dirty() || pending()),
                        title: "Checks the configuration, saves it and restarts the server so it takes effect. With viewers watching, the server keeps running and the change waits.",
                        onclick: move |_| {
                            spawn(async move {
                                let Some(c) = cfg.read().clone() else { return };
                                busy.set(true);
                                issues.set(Vec::new());
                                if dirty() {
                                    status.set("Saving…".into());
                                    match api::save_config(&c).await {
                                        Ok(r) => {
                                            let mut list = r.errors.clone();
                                            list.extend(r.warnings.clone());
                                            issues.set(list);
                                            if !r.saved {
                                                status.set(
                                                    "Not applied: the configuration has errors, listed below. Nothing was saved."
                                                        .into(),
                                                );
                                                busy.set(false);
                                                return;
                                            }
                                            baseline.set(Some(c.clone()));
                                            pending.set(true);
                                        }
                                        Err(e) => {
                                            status.set(format!(
                                                "Not applied: saving failed ({e}). Nothing was changed."
                                            ));
                                            busy.set(false);
                                            return;
                                        }
                                    }
                                }
                                status.set("Restarting the server…".into());
                                match api::apply_config(false).await {
                                    Ok((true, _)) => {
                                        // #208: the apply restarts the service;
                                        // wait for it to answer again, then
                                        // show what it runs.
                                        let mut back = false;
                                        for _ in 0..30 {
                                            platform::sleep_secs(2).await;
                                            if api::get_health().await.is_ok() {
                                                back = true;
                                                break;
                                            }
                                        }
                                        if !back {
                                            status.set(
                                                "Saved, but the server has not answered since its restart. Check the server."
                                                    .into(),
                                            );
                                        } else {
                                            match api::get_saved_config().await {
                                                Ok((saved, waiting)) => {
                                                    cfg.set(Some(saved.clone()));
                                                    baseline.set(Some(saved));
                                                    pending.set(waiting);
                                                    status.set(
                                                        "Applied. The server restarted and runs this configuration."
                                                            .into(),
                                                    );
                                                }
                                                Err(e) => status.set(format!(
                                                    "Applied, but reading the configuration back failed ({e})."
                                                )),
                                            }
                                        }
                                    }
                                    Ok((false, viewers)) => status.set(format!(
                                        "Saved, not running yet: {viewers} viewer(s) are watching, so the server did not restart. Press Apply again when they are done."
                                    )),
                                    Err(e) => status.set(format!(
                                        "Saved, but the restart request failed ({e}). Press Apply to try again."
                                    )),
                                }
                                busy.set(false);
                            });
                        },
                        "Apply"
                    }
                    span { class: "builder-state", "{state_text}" }
                    if dirty() && !busy() {
                        button {
                            class: "btn btn-small btn-ghost",
                            title: "Drop these edits and show the saved configuration again",
                            onclick: move |_| {
                                let saved = baseline.read().clone();
                                cfg.set(saved);
                                issues.set(Vec::new());
                                status.set(String::new());
                            },
                            "Discard changes"
                        }
                    }
                    button {
                        class: "btn btn-small btn-ghost",
                        title: "Check the configuration without saving it",
                        onclick: move |_| {
                            spawn(async move {
                                let Some(c) = cfg.read().clone() else { return };
                                match api::validate_config(&c).await {
                                    Ok(r) => {
                                        let mut list = r.errors.clone();
                                        list.extend(r.warnings.clone());
                                        status.set(if r.ok {
                                            "No errors found.".into()
                                        } else {
                                            "Errors found, listed below.".into()
                                        });
                                        issues.set(list);
                                    }
                                    Err(e) => status.set(format!("Check failed: {}", e)),
                                }
                            });
                        },
                        "Check"
                    }
                    // #55: the saved YAML, exactly as stored on the server
                    a {
                        class: "btn btn-small btn-ghost",
                        title: "Download the saved configuration file",
                        href: "{api::api_base_url()}/api/config/export",
                        download: "channels.yaml",
                        "Export YAML"
                    }
                }

                if !status.read().is_empty() {
                    div { class: "builder-status", "{status}" }
                }

                // #63: the working copy survives page changes — say so.
                if dirty() {
                    div {
                        class: "builder-draft-note",
                        span { "Changes are kept while you move between pages. Apply saves them and restarts the server." }
                    }
                }

                if !issues.read().is_empty() {
                    ul {
                        class: "builder-issues",
                        for w in issues.read().iter() {
                            li { "{w}" }
                        }
                    }
                }

                // #68: per-device kid mode toggle — an adult sets this once
                // on the kids' devices; it hides mature-flagged channels from
                // this browser's grid, guide, and channel selector.
                {
                    let mut kid = use_context::<Signal<KidMode>>();
                    rsx! {
                        div {
                            class: "builder-kidmode",
                            label {
                                input {
                                    r#type: "checkbox",
                                    checked: kid().0,
                                    onchange: move |e| {
                                        let on = e.value() == "true";
                                        kid.set(KidMode(on));
                                        document::eval(&format!(
                                            "window.localStorage.setItem('whatson-kid-mode','{}')",
                                            if on { "1" } else { "0" }
                                        ));
                                    },
                                }
                                " Kid mode on this device — hide channels marked mature"
                            }
                        }
                    }
                }

                match cfg.read().as_ref() {
                    None => rsx! { p { class: "loading", "Loading configuration…" } },
                    Some(config) => {
                        let channels = config.channels.clone();
                        rsx! {
                            components::WeatherSettingsCard { cfg }
                            components::TranscodeSettingsCard { cfg }
                            // Slug preview scratchpad (checks against channel 0's sources
                            // unless a channel card's own checker is used)
                            div {
                                class: "builder-slugcheck",
                                input {
                                    r#type: "text",
                                    placeholder: "Test a slug (e.g. some-show)…",
                                    value: "{preview_slug}",
                                    oninput: move |e| preview_slug.set(e.value()),
                                }
                                button {
                                    class: "btn btn-small",
                                    onclick: move |_| {
                                        spawn(async move {
                                            let slug = preview_slug.read().clone();
                                            let sources = cfg.read().as_ref()
                                                .and_then(|c| c.channels.first())
                                                .map(|ch| ch.media_sources.clone())
                                                .unwrap_or_default();
                                            match api::slug_preview(slug, &sources).await {
                                                Ok(r) => preview.set(r),
                                                Err(e) => preview.set(format!("check failed: {}", e)),
                                            }
                                        });
                                    },
                                    "Check slug"
                                }
                                span { class: "builder-preview", "{preview}" }
                            }

                            // Keyed by position ONLY. Including the channel id in
                            // the key meant every keystroke in the ID field changed
                            // the card's identity — Dioxus remounted it (editor
                            // collapsed, focus lost, one letter per click). The card
                            // addresses all state through cfg[index], so the index
                            // is the correct stable identity.
                            for (ci, _ch) in channels.iter().enumerate() {
                                ChannelCard {
                                    key: "{ci}",
                                    index: ci,
                                    cfg: cfg,
                                }
                            }

                            // #64: both templates creatable from the builder
                            button {
                                class: "btn",
                                onclick: move |_| {
                                    if let Some(c) = cfg.write().as_mut() {
                                        let n = c.channels.len() + 1;
                                        let mut nc = CoreChannel::new(
                                            ChannelId::new(format!("channel-{}", n)),
                                            format!("New Channel {}", n),
                                            ScheduleTemplate::Marathon {
                                                block_duration: None,
                                                // New channels play in listed order (#60);
                                                // existing configs default to rotate.
                                                order: crate::core::channel::MarathonOrder::Listed,
                                            },
                                        );
                                        nc.media_sources.push(MediaSource::new(
                                            std::path::PathBuf::from("/media/shows"),
                                        ));
                                        c.channels.push(nc);
                                    }
                                },
                                "➕ Marathon channel"
                            }
                            button {
                                class: "btn",
                                onclick: move |_| {
                                    if let Some(c) = cfg.write().as_mut() {
                                        let n = c.channels.len() + 1;
                                        let mut nc = CoreChannel::new(
                                            ChannelId::new(format!("channel-{}", n)),
                                            format!("New Channel {}", n),
                                            ScheduleTemplate::Serialized {
                                                block_duration: None,
                                                schedule_start: None,
                                                schedule: Default::default(),
                                            },
                                        );
                                        nc.media_sources.push(MediaSource::new(
                                            std::path::PathBuf::from("/media/shows"),
                                        ));
                                        c.channels.push(nc);
                                    }
                                },
                                "➕ Serialized channel"
                            }

                            p {
                                class: "builder-note",
                                "Settings not shown here (timing, dedup, aliases…) are kept as they are. Apply writes the YAML file, keeps the previous one as .bak, and restarts the server. With viewers watching, the server keeps running and Apply can be pressed again later."
                            }
                        }
                    }
                }
            }
        }
    }
}

/// #316: whether the edited configuration differs from the saved one.
/// Compared as JSON values, whose maps are sorted, so key order never counts.
/// False until both are known.
fn config_differs(
    edited: Option<&crate::core::config::AppConfig>,
    saved: Option<&crate::core::config::AppConfig>,
) -> bool {
    match (edited, saved) {
        (Some(a), Some(b)) => serde_json::to_value(a).ok() != serde_json::to_value(b).ok(),
        _ => false,
    }
}

/// One channel's editor card
#[component]
fn ChannelCard(index: usize, cfg: Signal<Option<crate::core::config::AppConfig>>) -> Element {
    use crate::core::channel::ScheduleTemplate;
    use crate::core::types::Weekday;

    const DAYS: [(Weekday, &str); 7] = [
        (Weekday::Monday, "monday"),
        (Weekday::Tuesday, "tuesday"),
        (Weekday::Wednesday, "wednesday"),
        (Weekday::Thursday, "thursday"),
        (Weekday::Friday, "friday"),
        (Weekday::Saturday, "saturday"),
        (Weekday::Sunday, "sunday"),
    ];

    let mut expanded = use_signal(|| false);
    let mut card_preview = use_signal(String::new);

    let Some(snapshot) = cfg
        .read()
        .as_ref()
        .and_then(|c| c.channels.get(index))
        .cloned()
    else {
        return rsx! {};
    };
    let (ttype, block_dur, sched_start, schedule) = match &snapshot.template {
        ScheduleTemplate::Serialized {
            block_duration,
            schedule_start,
            schedule,
        } => (
            "serialized",
            block_duration
                .map(|d| format!("{}m", d.num_minutes()))
                .unwrap_or_else(|| "auto".into()),
            schedule_start
                .map(|t| t.format("%H:%M").to_string())
                .unwrap_or_default(),
            Some(schedule.clone()),
        ),
        ScheduleTemplate::Marathon { block_duration, .. } => (
            "marathon",
            block_duration
                .map(|d| format!("{}m", d.num_minutes()))
                .unwrap_or_else(|| "auto".into()),
            String::new(),
            None,
        ),
        ScheduleTemplate::Movies { .. } => ("movies", String::new(), String::new(), None),
    };
    let marathon_order = match &snapshot.template {
        ScheduleTemplate::Marathon { order, .. } => Some(*order),
        _ => None,
    };
    let type_help = config_fields::type_help(ttype);

    rsx! {
        section {
            class: "channel-card",
            div {
                class: "channel-card-head",
                onclick: move |_| expanded.set(!expanded()),
                span { class: "cc-caret", if expanded() { "▾" } else { "▸" } }
                b { "{snapshot.name}" }
                span { class: "cc-id", "{snapshot.id.0}" }
                span { class: "cc-type", "{ttype}" }
            }

            if expanded() {
                div {
                    class: "channel-card-body",

                    div { class: "cc-row",
                        label { title: "Shown in the guide and in channel lists", "Name" }
                        input {
                            title: "Shown in the guide and in channel lists",
                            value: "{snapshot.name}",
                            oninput: move |e| {
                                if let Some(c) = cfg.write().as_mut() {
                                    if let Some(ch) = c.channels.get_mut(index) { ch.name = e.value(); }
                                }
                            },
                        }
                        label { title: "Short name used in addresses. Lower-case letters, digits and hyphens. Each channel needs its own.", "Id" }
                        input {
                            title: "Short name used in addresses. Lower-case letters, digits and hyphens. Each channel needs its own.",
                            value: "{snapshot.id.0}",
                            oninput: move |e| {
                                if let Some(c) = cfg.write().as_mut() {
                                    if let Some(ch) = c.channels.get_mut(index) { ch.id.0 = e.value(); }
                                }
                            },
                        }
                    }
                    // #64: template selector — both editors already exist in
                    // this card; the switch just converts the variant. Shared
                    // block_duration carries over; type-specific settings
                    // (day schedules / play order) reset on switch.
                    div { class: "cc-row",
                        label { "Type" }
                        if ttype == "movies" {
                            span { class: "cc-type", "movies" }
                        } else {
                            select {
                                title: "Marathon plays everything in its sources back to back. Serialized follows a weekly timetable of shows. Switching resets the settings that only one type has: day schedules, play order.",
                                value: "{ttype}",
                                onchange: move |e| {
                                    if let Some(c) = cfg.write().as_mut() {
                                        if let Some(ch) = c.channels.get_mut(index) {
                                            let bd = match &ch.template {
                                                ScheduleTemplate::Serialized { block_duration, .. }
                                                | ScheduleTemplate::Marathon { block_duration, .. } => *block_duration,
                                                _ => None,
                                            };
                                            ch.template = match e.value().as_str() {
                                                "serialized" => ScheduleTemplate::Serialized {
                                                    block_duration: bd,
                                                    schedule_start: None,
                                                    schedule: Default::default(),
                                                },
                                                _ => ScheduleTemplate::Marathon {
                                                    block_duration: bd,
                                                    order: crate::core::channel::MarathonOrder::Listed,
                                                },
                                            };
                                        }
                                    }
                                },
                                option { value: "marathon", "marathon" }
                                option { value: "serialized", "serialized" }
                            }
                        }
                    }
                    div { class: "cc-help", "{type_help}" }
                    if let Some(order) = marathon_order {
                        div { class: "cc-row",
                            label { title: "In which order a marathon channel plays its programs", "Order" }
                            select {
                                title: "Listed plays the sources in the order given here, each by file path. Rotate sorts everything by path as one pool and starts at another point each day.",
                                value: if order == crate::core::channel::MarathonOrder::Listed { "listed" } else { "rotate" },
                                onchange: move |e| {
                                    let picked = if e.value() == "rotate" {
                                        crate::core::channel::MarathonOrder::Rotate
                                    } else {
                                        crate::core::channel::MarathonOrder::Listed
                                    };
                                    if let Some(c) = cfg.write().as_mut() {
                                        if let Some(ch) = c.channels.get_mut(index) {
                                            if let ScheduleTemplate::Marathon { order, .. } = &mut ch.template {
                                                *order = picked;
                                            }
                                        }
                                    }
                                },
                                option { value: "listed", selected: order == crate::core::channel::MarathonOrder::Listed, "listed" }
                                option { value: "rotate", selected: order == crate::core::channel::MarathonOrder::Rotate, "rotate" }
                            }
                        }
                    }
                    div { class: "cc-row",
                        label { title: "Audio track to prefer, as a three-letter language code such as jpn or eng. Empty plays a file's first track.", "Audio lang" }
                        input {
                            title: "Audio track to prefer, as a three-letter language code such as jpn or eng. Empty plays a file's first track.",
                            value: snapshot.audio_language.clone().unwrap_or_default(),
                            placeholder: "jpn (blank = first track)",
                            oninput: move |e| {
                                if let Some(c) = cfg.write().as_mut() {
                                    if let Some(ch) = c.channels.get_mut(index) {
                                        let v = e.value();
                                        ch.audio_language = if v.is_empty() { None } else { Some(v) };
                                    }
                                }
                            },
                        }
                        label { title: "Subtitles to draw into the picture, as a three-letter language code such as eng. Empty shows none.", "Sub lang" }
                        input {
                            title: "Subtitles to draw into the picture, as a three-letter language code such as eng. Empty shows none.",
                            value: snapshot.subtitle_language.clone().unwrap_or_default(),
                            placeholder: "eng (blank = none)",
                            oninput: move |e| {
                                if let Some(c) = cfg.write().as_mut() {
                                    if let Some(ch) = c.channels.get_mut(index) {
                                        let v = e.value();
                                        ch.subtitle_language = if v.is_empty() { None } else { Some(v) };
                                    }
                                }
                            },
                        }
                    }

                    if ttype != "movies" {
                        div { class: "cc-row",
                            label { title: "Length of one slot. auto gives each program its own length, with no gaps. A number of minutes, such as 30m, makes fixed slots.", "Block" }
                            components::TypedField {
                                model: block_dur.clone(),
                                placeholder: "auto or 30m",
                                title: "Length of one slot. auto gives each program its own length, with no gaps. A number of minutes, such as 30m, makes fixed slots.",
                                read: move |text: String| {
                                    let parsed = config_fields::parse_block(&text);
                                    (config_fields::block_text(parsed.unwrap_or(None)), parsed.is_ok())
                                },
                                on_edit: move |text: String| {
                                    if let Some(c) = cfg.write().as_mut() {
                                        if let Some(ch) = c.channels.get_mut(index) {
                                            let parsed = config_fields::parse_block(&text).unwrap_or(None);
                                            match &mut ch.template {
                                                ScheduleTemplate::Serialized { block_duration, .. }
                                                | ScheduleTemplate::Marathon { block_duration, .. } => {
                                                    *block_duration = parsed;
                                                }
                                                _ => {}
                                            }
                                        }
                                    }
                                },
                            }
                            if ttype == "serialized" {
                                label { title: "When a day's list begins, as HH:MM on the server's clock. Hours before it still belong to the day before. Empty starts days at midnight UTC.", "Sign-on" }
                                components::TypedField {
                                    model: sched_start.clone(),
                                    placeholder: "07:00 (blank = midnight)",
                                    title: "When a day's list begins, as HH:MM on the server's clock. Hours before it still belong to the day before. Empty starts days at midnight UTC.",
                                    read: move |text: String| {
                                        let parsed = config_fields::parse_sign_on(&text);
                                        (config_fields::sign_on_text(parsed.unwrap_or(None)), parsed.is_ok())
                                    },
                                    on_edit: move |text: String| {
                                        if let Some(c) = cfg.write().as_mut() {
                                            if let Some(ch) = c.channels.get_mut(index) {
                                                if let ScheduleTemplate::Serialized { schedule_start, .. } = &mut ch.template {
                                                    *schedule_start = config_fields::parse_sign_on(&text).unwrap_or(None);
                                                }
                                            }
                                        }
                                    },
                                }
                            }
                        }
                    }

                    // #318: media sources as a list, each with its excludes
                    div { class: "cc-col",
                        label {
                            title: "Where this channel's programs come from. A source is a folder, one media file, or an .m3u playlist.",
                            "Media sources"
                        }
                        for (si, source) in snapshot.media_sources.iter().enumerate() {
                            div { class: "cc-source", key: "{si}",
                                div { class: "cc-row",
                                    label { "Path" }
                                    components::TypedField {
                                        model: source.path.to_string_lossy().to_string(),
                                        placeholder: "/media/shows",
                                        title: "A folder, one media file, or an .m3u playlist, as the server sees it",
                                        read: move |text: String| {
                                            let path = text.trim().to_string();
                                            let filled = !path.is_empty();
                                            (path, filled)
                                        },
                                        on_edit: move |text: String| {
                                            if let Some(c) = cfg.write().as_mut() {
                                                if let Some(s) = c.channels.get_mut(index).and_then(|ch| ch.media_sources.get_mut(si)) {
                                                    s.path = std::path::PathBuf::from(text.trim());
                                                }
                                            }
                                        },
                                    }
                                    label {
                                        class: "cc-check",
                                        title: "Also take files from folders inside this one",
                                        input {
                                            r#type: "checkbox",
                                            checked: source.recursive,
                                            onchange: move |e| {
                                                let on = e.checked();
                                                if let Some(c) = cfg.write().as_mut() {
                                                    if let Some(s) = c.channels.get_mut(index).and_then(|ch| ch.media_sources.get_mut(si)) {
                                                        s.recursive = on;
                                                    }
                                                }
                                            },
                                        }
                                        " Subfolders"
                                    }
                                    button {
                                        class: "btn btn-small btn-ghost",
                                        title: "Take this source off the channel",
                                        onclick: move |_| {
                                            if let Some(c) = cfg.write().as_mut() {
                                                if let Some(ch) = c.channels.get_mut(index) {
                                                    if si < ch.media_sources.len() {
                                                        ch.media_sources.remove(si);
                                                    }
                                                }
                                            }
                                        },
                                        "Remove"
                                    }
                                }
                                div { class: "cc-row",
                                    label { "Exclude" }
                                    components::TypedField {
                                        rows: 2,
                                        model: config_fields::excludes_text(&source.exclude),
                                        placeholder: "One per line. Text found anywhere in a file's path, or a pattern with * and ?",
                                        title: "Files whose path matches a line stay off this channel. Other channels and the queue still have them. Case does not count. * stands for any run of characters and ? for one, so Reboot*S01 excludes season 1 of a reboot.",
                                        read: move |text: String| {
                                            (config_fields::excludes_text(&config_fields::parse_excludes(&text)), true)
                                        },
                                        on_edit: move |text: String| {
                                            if let Some(c) = cfg.write().as_mut() {
                                                if let Some(s) = c.channels.get_mut(index).and_then(|ch| ch.media_sources.get_mut(si)) {
                                                    s.exclude = config_fields::parse_excludes(&text);
                                                }
                                            }
                                        },
                                    }
                                }
                            }
                        }
                        button {
                            class: "btn btn-small",
                            title: "Add one more folder, file or playlist to this channel",
                            onclick: move |_| {
                                if let Some(c) = cfg.write().as_mut() {
                                    if let Some(ch) = c.channels.get_mut(index) {
                                        ch.media_sources.push(crate::core::media::MediaSource::new(
                                            std::path::PathBuf::new(),
                                        ));
                                    }
                                }
                            },
                            "Add source"
                        }
                    }

                    // Bump pool
                    div { class: "cc-row",
                        label { title: "Folder of short clips that play between programs. Empty plays none.", "Bump pool" }
                        components::TypedField {
                            title: "Folder of short clips that play between programs. Empty plays none.",
                            model: snapshot.commercial_config.pools.first()
                                .map(|p| p.path.to_string_lossy().to_string())
                                .unwrap_or_default(),
                            placeholder: "/media/bumps (blank = none)",
                            read: move |text: String| {
                                let path = config_fields::parse_path(&text);
                                (path.map(|p| p.to_string_lossy().to_string()).unwrap_or_default(), true)
                            },
                            on_edit: move |text: String| {
                                if let Some(c) = cfg.write().as_mut() {
                                    if let Some(ch) = c.channels.get_mut(index) {
                                        match config_fields::parse_path(&text) {
                                            None => ch.commercial_config.pools.clear(),
                                            Some(path) => {
                                                if let Some(p) = ch.commercial_config.pools.first_mut() {
                                                    p.path = path;
                                                } else {
                                                    ch.commercial_config.pools.push(
                                                        crate::core::channel::CommercialPool {
                                                            path,
                                                            weight: 1.0,
                                                            tags: Vec::new(),
                                                        },
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            },
                        }
                    }

                    // #68: explicit mature tickbox — the owner-ruled design
                    // (no content-aware rating inference; the channel author
                    // answers once).
                    div { class: "cc-row",
                        label { title: "Hides this channel on devices with kid mode on", "Mature audiences" }
                        input {
                            r#type: "checkbox",
                            checked: snapshot.mature,
                            onchange: move |e| {
                                if let Some(c) = cfg.write().as_mut() {
                                    if let Some(ch) = c.channels.get_mut(index) {
                                        ch.mature = e.value() == "true";
                                    }
                                }
                            },
                        }
                    }

                    // Day schedules (serialized only)
                    if let Some(schedule) = schedule {
                        for (day, label) in DAYS {
                            {
                                let text = schedule.get(&day)
                                    .map(|v| v.join(" "))
                                    .unwrap_or_default();
                                rsx! {
                                    div { class: "cc-col",
                                        label { title: "Shows for this day, in slot order", "{label}" }
                                        components::TypedField {
                                            rows: 2,
                                            placeholder: "slugs separated by spaces",
                                            title: "Show slugs in slot order, separated by spaces. A slug is a show's folder name in lower case with hyphens: Some Show becomes some-show. Every airing plays that show's next episode. A list shorter than the day starts over.",
                                            model: text.clone(),
                                            read: move |typed: String| {
                                                (config_fields::slugs_text(&config_fields::parse_slugs(&typed)), true)
                                            },
                                            on_edit: move |typed: String| {
                                                if let Some(c) = cfg.write().as_mut() {
                                                    if let Some(ch) = c.channels.get_mut(index) {
                                                        if let ScheduleTemplate::Serialized { schedule, .. } = &mut ch.template {
                                                            let slugs = config_fields::parse_slugs(&typed);
                                                            if slugs.is_empty() {
                                                                schedule.remove(&day);
                                                            } else {
                                                                schedule.insert(day, slugs);
                                                            }
                                                        }
                                                    }
                                                }
                                            },
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Per-card slug check against THIS channel's sources
                    div { class: "cc-row",
                        input {
                            r#type: "text",
                            placeholder: "check a slug against this channel…",
                            onchange: move |e| {
                                let slug = e.value();
                                spawn(async move {
                                    let sources = cfg.read().as_ref()
                                        .and_then(|c| c.channels.get(index))
                                        .map(|ch| ch.media_sources.clone())
                                        .unwrap_or_default();
                                    match api::slug_preview(slug, &sources).await {
                                        Ok(r) => card_preview.set(r),
                                        Err(e2) => card_preview.set(format!("check failed: {}", e2)),
                                    }
                                });
                            },
                        }
                        span { class: "builder-preview", "{card_preview}" }
                    }

                    button {
                        class: "btn btn-small btn-danger",
                        onclick: move |_| {
                            if let Some(c) = cfg.write().as_mut() {
                                if index < c.channels.len() {
                                    c.channels.remove(index);
                                }
                            }
                        },
                        "Delete channel"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod queue_session_tests {
    use super::*;

    #[test]
    fn test_nicknames_fall_back_to_the_device_tail() {
        // #120
        assert_eq!(default_nickname("dev-m3k9x2-1a2b3c"), "Device 2b3c");
        assert_eq!(
            nickname_from("  Living room ", "dev-m3k9x2-1a2b3c"),
            "Living room"
        );
        assert_eq!(nickname_from("   ", "dev-m3k9x2-1a2b3c"), "Device 2b3c");
        assert_eq!(nickname_from(&"x".repeat(60), "dev-1").len(), 40);
    }
}

#[cfg(test)]
mod config_page_tests {
    use super::*;
    use crate::core::config::AppConfig;

    #[test]
    fn test_config_differs_needs_both_and_ignores_key_order() {
        // #316: Apply is offered only for a real difference.
        let yaml = "channels:\n  - id: \"a\"\n    name: \"A\"\n    template:\n      type: marathon\n      block_duration: \"auto\"\n    media_sources:\n      - path: \"/media\"\n";
        let saved = AppConfig::from_yaml_str(yaml).unwrap();
        let reread = AppConfig::from_yaml_str(&serde_yaml::to_string(&saved).unwrap()).unwrap();
        assert!(!config_differs(Some(&reread), Some(&saved)));
        assert!(!config_differs(None, Some(&saved)));
        assert!(!config_differs(Some(&saved), None));

        let mut edited = saved.clone();
        edited.channels[0].name = "B".into();
        assert!(config_differs(Some(&edited), Some(&saved)));
    }
}

#[cfg(test)]
mod browse_sort_tests {
    use super::*;

    fn e(
        name: &str,
        is_dir: bool,
        mtime: Option<u64>,
        size: Option<u64>,
    ) -> types::BrowseEntryInfo {
        types::BrowseEntryInfo {
            name: name.into(),
            path: format!("/m/{}", name),
            is_dir,
            is_media: !is_dir,
            size_bytes: size,
            mtime,
        }
    }

    fn names(v: &[types::BrowseEntryInfo]) -> Vec<&str> {
        v.iter().map(|x| x.name.as_str()).collect()
    }

    #[test]
    fn dirs_always_lead_regardless_of_mode() {
        for mode in [
            BrowseSort::Name,
            BrowseSort::Newest,
            BrowseSort::Oldest,
            BrowseSort::Largest,
        ] {
            let mut v = vec![
                e("zz.mkv", false, Some(50), Some(1)),
                e("Beta", true, None, None),
                e("aa.mkv", false, Some(99), Some(9)),
                e("Alpha", true, None, None),
            ];
            sort_browse_entries(&mut v, mode);
            assert!(v[0].is_dir && v[1].is_dir, "dirs lead, mode {:?}", mode);
        }
    }

    #[test]
    fn newest_orders_directories_within_their_group() {
        let mut v = vec![
            e("Old Show", true, Some(10), None),
            e("Fresh Show", true, Some(100), None),
            e("Unknown Show", true, None, None),
            e("clip.mkv", false, Some(999), None),
        ];
        sort_browse_entries(&mut v, BrowseSort::Newest);
        assert_eq!(
            names(&v),
            vec!["Fresh Show", "Old Show", "Unknown Show", "clip.mkv"]
        );
    }

    #[test]
    fn largest_leaves_dirs_name_ordered() {
        let mut v = vec![
            e("Zeta", true, Some(5), None),
            e("Alpha", true, Some(9), None),
        ];
        sort_browse_entries(&mut v, BrowseSort::Largest);
        assert_eq!(names(&v), vec!["Alpha", "Zeta"]);
    }

    #[test]
    fn newest_puts_recent_files_first_and_missing_mtime_last() {
        let mut v = vec![
            e("old.mkv", false, Some(10), None),
            e("unknown.mkv", false, None, None),
            e("new.mkv", false, Some(100), None),
        ];
        sort_browse_entries(&mut v, BrowseSort::Newest);
        assert_eq!(names(&v), vec!["new.mkv", "old.mkv", "unknown.mkv"]);
    }

    #[test]
    fn oldest_is_reverse_of_newest_with_missing_mtime_still_last() {
        let mut v = vec![
            e("new.mkv", false, Some(100), None),
            e("unknown.mkv", false, None, None),
            e("old.mkv", false, Some(10), None),
        ];
        sort_browse_entries(&mut v, BrowseSort::Oldest);
        assert_eq!(names(&v), vec!["old.mkv", "new.mkv", "unknown.mkv"]);
    }

    #[test]
    fn largest_by_size_then_name() {
        let mut v = vec![
            e("b.mkv", false, None, Some(5)),
            e("a.mkv", false, None, Some(5)),
            e("big.mkv", false, None, Some(500)),
        ];
        sort_browse_entries(&mut v, BrowseSort::Largest);
        assert_eq!(names(&v), vec!["big.mkv", "a.mkv", "b.mkv"]);
    }

    #[test]
    fn name_sort_is_case_insensitive() {
        let mut v = vec![
            e("beta.mkv", false, None, None),
            e("Alpha.mkv", false, None, None),
        ];
        sort_browse_entries(&mut v, BrowseSort::Name);
        assert_eq!(names(&v), vec!["Alpha.mkv", "beta.mkv"]);
    }
}

#[cfg(test)]
mod selection_tests {
    use super::{deselect_all, select_all, toggle_selection};

    #[test]
    fn click_order_is_preserved() {
        let mut v = Vec::new();
        for p in ["c.mkv", "a.mkv", "b.mkv"] {
            toggle_selection(&mut v, p);
        }
        assert_eq!(v, vec!["c.mkv", "a.mkv", "b.mkv"]);
    }

    #[test]
    fn reclick_deselects_without_disturbing_order() {
        let mut v = Vec::new();
        for p in ["c.mkv", "a.mkv", "b.mkv"] {
            toggle_selection(&mut v, p);
        }
        toggle_selection(&mut v, "a.mkv");
        assert_eq!(v, vec!["c.mkv", "b.mkv"]);
    }

    #[test]
    fn reselect_after_deselect_appends_at_the_end() {
        let mut v = Vec::new();
        for p in ["c.mkv", "a.mkv", "b.mkv"] {
            toggle_selection(&mut v, p);
        }
        toggle_selection(&mut v, "c.mkv");
        toggle_selection(&mut v, "c.mkv");
        assert_eq!(v, vec!["a.mkv", "b.mkv", "c.mkv"]);
    }

    #[test]
    fn no_duplicates_from_double_toggle_pairs() {
        let mut v = Vec::new();
        toggle_selection(&mut v, "x.mkv");
        toggle_selection(&mut v, "x.mkv");
        assert!(v.is_empty());
    }

    fn paths(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn select_all_appends_unselected_in_display_order_after_manual_picks() {
        // rows 4,5,6 picked manually (ordinals 1,2,3); Select all brings
        // rows 1,2,3 in as ordinals 4,5,6 — the reported acceptance case.
        let visible = paths(&["r1", "r2", "r3", "r4", "r5", "r6"]);
        let mut sel = paths(&["r4", "r5", "r6"]);
        select_all(&mut sel, &visible);
        assert_eq!(sel, paths(&["r4", "r5", "r6", "r1", "r2", "r3"]));
    }

    #[test]
    fn select_all_accumulates_across_folders() {
        let mut sel = Vec::new();
        select_all(&mut sel, &paths(&["a1", "a2"]));
        select_all(&mut sel, &paths(&["b1", "b2", "b3"]));
        assert_eq!(sel, paths(&["a1", "a2", "b1", "b2", "b3"]));
    }

    #[test]
    fn select_all_is_idempotent() {
        let mut sel = paths(&["x"]);
        select_all(&mut sel, &paths(&["x", "y"]));
        let snapshot = sel.clone();
        select_all(&mut sel, &paths(&["x", "y"]));
        assert_eq!(sel, snapshot);
    }

    #[test]
    fn deselect_all_removes_only_the_current_folder_preserving_the_rest() {
        // A fully selected, then B fully selected; deselect-all in A leaves
        // B intact, in order, renumbering from 1.
        let mut sel = paths(&["a1", "a2", "b1", "b2", "b3"]);
        deselect_all(&mut sel, &paths(&["a1", "a2"]));
        assert_eq!(sel, paths(&["b1", "b2", "b3"]));
    }

    #[test]
    fn deselect_all_then_select_all_round_trips_in_display_order() {
        let visible = paths(&["r1", "r2", "r3"]);
        let mut sel = paths(&["r2", "r1", "r3"]); // manual, scrambled order
        deselect_all(&mut sel, &visible);
        assert!(sel.is_empty());
        select_all(&mut sel, &visible);
        assert_eq!(sel, visible); // fresh select-all = display order
    }

    #[test]
    fn deselect_all_on_empty_visible_is_a_noop() {
        let mut sel = paths(&["keep"]);
        deselect_all(&mut sel, &[]);
        assert_eq!(sel, paths(&["keep"]));
    }
}
