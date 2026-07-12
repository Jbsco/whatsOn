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
use types::{ChannelInfo, PlaybackState, ScheduleBlockInfo, TimelineScale};

/// Global configuration state
#[derive(Clone, Debug, Default)]
pub struct AppConfig {
    pub config_path: Option<PathBuf>,
    pub web_port: u16,
}

/// Main App component with routing
#[component]
pub fn App() -> Element {
    // Provide config via context
    use_context_provider(|| Signal::new(AppConfig::default()));

    rsx! {
        // Inject CSS inline to ensure it works in both web and desktop
        style {
            dangerous_inner_html: styles::CSS_STYLES
        }
        Router::<Route> {}
    }
}

/// Application routes
#[derive(Clone, Routable, Debug, PartialEq)]
pub enum Route {
    #[route("/")]
    Home {},
    #[route("/guide")]
    Guide {},
    #[route("/channel/:id")]
    Channel { id: String },
    #[route("/player?:channel")]
    Player { channel: String },
    #[route("/queue")]
    Queue {},
    #[route("/config")]
    Config {},
}

/// Launch the Dioxus application with configuration
pub fn launch_app_with_config(config: AppConfig) {
    // Set the API base URL from config before launching
    let api_url = format!("http://localhost:{}", config.web_port);
    api::set_api_base_url(api_url);

    // Store config in a global that's accessible to the app
    *GLOBAL_CONFIG.lock().unwrap() = Some(config);

    dioxus::launch(App);
}

/// Launch the Dioxus application (legacy API)
pub fn launch_app() {
    launch_app_with_config(AppConfig::default());
}

/// Global configuration storage (initialized before Dioxus runtime)
use std::sync::Mutex;
static GLOBAL_CONFIG: Mutex<Option<AppConfig>> = Mutex::new(None);

/// Get the global config (call from within components using use_hook or similar)
pub fn get_global_config() -> AppConfig {
    GLOBAL_CONFIG.lock().unwrap().clone().unwrap_or_default()
}

/// Home page - matches existing HTML structure
#[component]
pub fn Home() -> Element {
    // Fetch channels from the backend API
    let channels_resource = use_resource(api::get_channels);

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
                                channels: channels.clone()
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
                    h3 { "Quick Actions" }
                    div {
                        class: "action-buttons",
                        Link {
                            to: Route::Guide {},
                            class: "btn btn-primary",
                            "View Channel Guide"
                        }
                        Link {
                            to: Route::Player { channel: String::new() },
                            class: "btn btn-secondary",
                            "Open Player"
                        }
                    }
                }
            }
        }
    }
}

/// Channel Guide page - matches existing HTML structure
#[component]
pub fn Guide() -> Element {
    let mut scale = use_signal(|| TimelineScale::FourHours);
    let mut selected_channel = use_signal(|| Option::<String>::None);

    // Fetch channels from backend
    let channels_resource = use_resource(api::get_channels);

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

    // Get selected channel playback state
    let playback_resource = use_resource(move || {
        let channel_id = selected_channel.read().clone();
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

                    PipPlayer {
                        channel_id: selected_channel.read().clone(),
                        channel_name: selected_channel_name.clone(),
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
                                    channels: channels.clone(),
                                    blocks: all_blocks,
                                    scale: *scale.read(),
                                    selected_channel: selected_channel.read().clone(),
                                    on_channel_select: move |id: String| selected_channel.set(Some(id)),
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
                class: "video-wrapper",

                VideoPlayer {
                    channel_id: channel_id.clone(),
                    autoplay: true,
                    show_controls: true,
                }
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
                            {block.start_time.format("%H:%M").to_string()}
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

/// Player page - regular layout with video player and controls.
/// `channel` (query param, e.g. /player?channel=queue) preselects and starts
/// a channel — used by the Queue page's fullscreen link and the PIP expander.
#[component]
pub fn Player(channel: String) -> Element {
    let initial = if channel.is_empty() {
        None
    } else {
        Some(channel.clone())
    };
    let has_initial = initial.is_some();
    let mut selected_channel = use_signal(|| initial);
    let mut is_playing = use_signal(|| has_initial);

    // Tick every second so position display advances in real time
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move {
        loop {
            platform::sleep_secs(1).await;
            tick.set(tick() + 1);
        }
    });

    // Fetch channels for channel selector
    let channels_resource = use_resource(api::get_channels);

    // Get playback for selected channel
    let playback_resource = use_resource(move || {
        let channel_id = selected_channel.read().clone();
        async move {
            if let Some(id) = channel_id {
                get_current_playback(id).await.ok()
            } else {
                None
            }
        }
    });

    // Compute live position for info panel (tick drives re-render)
    let _tick = tick();
    let player_position_info = match playback_resource.read().as_ref() {
        Some(Some(playback)) => {
            let elapsed = Utc::now()
                .signed_duration_since(playback.block_start)
                .num_seconds()
                .max(0) as f64;
            let position = elapsed.min(playback.duration_seconds);
            Some((position, playback.duration_seconds))
        }
        _ => None,
    };

    rsx! {
        Layout {
            main {
                class: "player",

                div {
                    class: "player-main",

                    // Video container with controls
                    div {
                        class: "video-container",

                        // Video player — always autoplay when a channel is selected
                        if let Some(channel_id) = selected_channel.read().clone() {
                            VideoPlayer {
                                channel_id: channel_id,
                                autoplay: true,
                                show_controls: true,
                            }
                        } else {
                            div {
                                class: "video-placeholder",
                                style: "background: #000; color: #fff; display: flex; align-items: center; justify-content: center; height: 100%;",
                                "Select a channel to start watching"
                            }
                        }

                        // Player controls
                        div {
                            class: "player-controls",

                            button {
                                class: "btn",
                                onclick: move |_| is_playing.set(true),
                                "Play"
                            }
                            button {
                                class: "btn",
                                onclick: move |_| is_playing.set(false),
                                "Pause"
                            }
                            button {
                                class: "btn",
                                onclick: move |_| {
                                    is_playing.set(false);
                                    selected_channel.set(None);
                                },
                                "Stop"
                            }

                            // Channel selector
                            select {
                                class: "channel-select",
                                value: selected_channel.read().clone().unwrap_or_default(),
                                onchange: move |evt| {
                                    let value = evt.value();
                                    if value.is_empty() {
                                        is_playing.set(false);
                                        selected_channel.set(None);
                                    } else {
                                        selected_channel.set(Some(value));
                                        is_playing.set(true);
                                    }
                                },
                                option { value: "", "Select Channel..." }

                                // The ad-hoc playlist plays through the same
                                // path as any channel under the reserved id.
                                option { value: "queue", "▶ Playlist Queue" }

                                if let Some(Ok(channels)) = channels_resource.read().as_ref() {
                                    for ch in channels.iter() {
                                        option {
                                            value: "{ch.id}",
                                            "{ch.name}"
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Info panel
                    div {
                        class: "info-panel",

                        h3 { "Current Program" }
                        div {
                            class: "program-info",
                            if let Some(channel) = selected_channel.read().clone() {
                                if let Some(Some(playback)) = playback_resource.read().as_ref() {
                                    if let Some(ref media) = playback.current_media {
                                        p { "Channel: {channel}" }
                                        p { "Program: {media.title}" }
                                        p { "Status: " if playback.is_playing { "Playing" } else { "Paused" } }
                                        if let Some((pos, dur)) = player_position_info {
                                            p { "Position: {format_duration(pos)} / {format_duration(dur)}" }
                                        }
                                    } else {
                                        p { "No media playing" }
                                    }
                                } else {
                                    p { "Loading..." }
                                }
                            } else {
                                p { "Select a channel to start watching" }
                            }
                        }

                        h3 { "System Info" }
                        div {
                            class: "system-info",
                            if let Some(Ok(channels)) = channels_resource.read().as_ref() {
                                div {
                                    class: "info-row",
                                    span { class: "label", "Channels:" }
                                    span { class: "value", "{channels.len()}" }
                                }
                            }
                            div {
                                class: "info-row",
                                span { class: "label", "Status:" }
                                span { class: "value", if *is_playing.read() { "Playing" } else { "Idle" } }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Ad-hoc playlist queue page: search the library, enqueue files, and watch
/// the queue play through the standard streaming path (fullscreen via Player).
#[component]
pub fn Queue() -> Element {
    let mut search = use_signal(String::new);
    let mut results = use_signal(Vec::<types::LibraryItemInfo>::new);
    let mut refresh = use_signal(|| 0u32);
    let mut status = use_signal(String::new);
    // uid of the pending item currently being dragged (for reorder)
    let mut dragged = use_signal(|| Option::<u64>::None);
    // Picker mode: false = browse the server media dirs (default), true = search
    let mut show_search = use_signal(|| false);
    // Current directory in the file browser (None = the media roots)
    let mut browse_path = use_signal(|| Option::<String>::None);
    // Selected file paths (multi-select across directories)
    let mut selected = use_signal(std::collections::HashSet::<String>::new);

    let browse_res = use_resource(move || {
        let p = browse_path.read().clone();
        async move { api::browse(p).await.ok().unwrap_or_default() }
    });

    let add_selected = move || {
        let paths: Vec<String> = selected.read().iter().cloned().collect();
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

    let queue_resource = use_resource(move || {
        let _ = refresh();
        async move { api::get_queue().await.ok().unwrap_or_default() }
    });

    let run_search = move || {
        spawn(async move {
            let q = search.read().clone();
            match api::search_library(q).await {
                Ok(items) => {
                    status.set(format!("{} result(s)", items.len()));
                    results.set(items);
                }
                Err(e) => status.set(format!("Search failed: {}", e)),
            }
        });
    };

    rsx! {
        Layout {
            main {
                class: "queue-page",

                div {
                    class: "queue-header",
                    h2 { "Playlist Queue" }
                    Link {
                        to: Route::Player { channel: "queue".to_string() },
                        class: "btn btn-small",
                        "Watch fullscreen ▶"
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
                                    oninput: move |e| search.set(e.value()),
                                    onkeydown: move |e| if e.key() == Key::Enter { run_search() },
                                }
                                button { class: "btn btn-small", onclick: move |_| run_search(), "Search" }
                            }
                            span { class: "queue-status", "{status}" }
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
                                    let entries = data.entries.clone();
                                    let sel_count = selected.read().len();
                                    rsx! {
                                        div {
                                            class: "browse-bar",
                                            button {
                                                class: "btn btn-small",
                                                disabled: at_root,
                                                onclick: move |_| browse_path.set(parent.clone()),
                                                "⬆ Up"
                                            }
                                            span { class: "browse-path", title: "{here}", "{here}" }
                                        }
                                        span { class: "queue-status", "{status}" }
                                        div {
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
                                                                    browse_path.set(Some(go.clone()));
                                                                },
                                                                span { class: "browse-icon", "📁" }
                                                                div { class: "browse-name", "{entry.name}" }
                                                                span { class: "browse-chevron", "›" }
                                                            }
                                                        }
                                                    }
                                                } else {
                                                    {
                                                        let p = entry.path.clone();
                                                        let is_sel = selected.read().contains(&p);
                                                        rsx! {
                                                            div {
                                                                class: if is_sel { "browse-row browse-file selected" } else { "browse-row browse-file" },
                                                                key: "{entry.path}",
                                                                onclick: move |_| {
                                                                    let mut s = selected.write();
                                                                    if s.contains(&p) { s.remove(&p); } else { s.insert(p.clone()); }
                                                                },
                                                                span { class: "browse-check", if is_sel { "☑" } else { "☐" } }
                                                                span { class: "browse-icon", "🎬" }
                                                                div { class: "browse-name", "{entry.name}" }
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
                                                disabled: sel_count == 0,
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

                        // Inline preview: watch the queue while building it.
                        // Only mounted once something is playing.
                        if queue_resource.read().as_ref().is_some_and(|q| q.current.is_some()) {
                            div {
                                class: "queue-preview",
                                VideoPlayer {
                                    channel_id: "queue".to_string(),
                                    show_controls: true,
                                }
                            }
                        }

                        h3 { "Up next" }
                        match queue_resource.read().as_ref() {
                            Some(q) => {
                                let has_current = q.current.is_some();
                                let pending_uids: Vec<u64> = q.items.iter().map(|i| i.uid).collect();
                                rsx! {
                                    if let Some(cur) = q.current.clone() {
                                        div {
                                            class: "queue-now-playing",
                                            span { class: "np-label", "NOW PLAYING" }
                                            div { class: "np-title", "{cur.title}" }
                                            span {
                                                class: "np-time",
                                                "{format_hms(cur.offset_seconds)} / {format_hms(cur.duration_seconds)}"
                                            }
                                            button {
                                                class: "btn btn-small btn-danger",
                                                onclick: move |_| {
                                                    let uid = cur.uid;
                                                    spawn(async move {
                                                        let _ = api::remove_queued(uid).await;
                                                        refresh.set(refresh() + 1);
                                                    });
                                                },
                                                "Skip"
                                            }
                                        }
                                    }
                                    for entry in q.items.iter().cloned() {
                                        {
                                            let row_uid = entry.uid;
                                            let is_dragged = *dragged.read() == Some(row_uid);
                                            let pending = pending_uids.clone();
                                            rsx! {
                                                div {
                                                    class: if is_dragged { "queue-item-row dragging" } else { "queue-item-row" },
                                                    key: "{entry.uid}",
                                                    draggable: true,
                                                    ondragstart: move |_| dragged.set(Some(row_uid)),
                                                    ondragover: move |e| e.prevent_default(),
                                                    ondragend: move |_| dragged.set(None),
                                                    ondrop: move |_| {
                                                        let src = *dragged.read();
                                                        dragged.set(None);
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
                                                    span { class: "drag-handle", "⠿" }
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

/// Configuration page
#[component]
pub fn Config() -> Element {
    rsx! {
        Layout {
            main {
                class: "config",

                section {
                    class: "welcome",
                    h2 { "Configuration" }
                    p { "Configuration panel coming soon with Dioxus!" }
                }
            }
        }
    }
}
