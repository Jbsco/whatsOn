//! Dioxus Frontend for whatsOn
//! 
//! Phase 3: Single Rust codebase for web (WASM) and desktop (native)
//! Replaces Askama templates and vanilla JS

use dioxus::prelude::*;
use std::path::PathBuf;

pub mod components;
pub mod types;
pub mod styles;

use components::*;
use types::{ChannelInfo, TimelineScale, ScheduleBlockInfo};
use chrono::{Utc, Duration};

/// Global configuration state
#[derive(Clone, Debug, Default)]
pub struct AppConfig {
    pub config_path: Option<PathBuf>,
    pub web_port: u16,
    pub demo_mode: bool,
}

/// Global signals for app state
pub static CONFIG: GlobalSignal<AppConfig> = Signal::global(|| AppConfig::default());

/// Main App component with routing
#[component]
pub fn App() -> Element {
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
    #[route("/player")]
    Player {},
    #[route("/config")]
    Config {},
}

/// Launch the Dioxus application with configuration
pub fn launch_app_with_config(_config: AppConfig) {
    // In the future, set the global config before launching
    // For now, CONFIG is initialized with defaults in the GlobalSignal
    dioxus::launch(App);
}

/// Launch the Dioxus application (legacy API)
pub fn launch_app() {
    launch_app_with_config(AppConfig::default());
}

/// Home page - matches existing HTML structure
#[component]
pub fn Home() -> Element {
    // Demo channels
    let channels = vec![
        ChannelInfo {
            id: "80s-anime".to_string(),
            name: "Classic Anime Hour".to_string(),
            media_type: "serialized".to_string(),
            is_live: true,
        },
        ChannelInfo {
            id: "90s-anime".to_string(),
            name: "90s Anime Block".to_string(),
            media_type: "serialized".to_string(),
            is_live: true,
        },
        ChannelInfo {
            id: "brit-comedy".to_string(),
            name: "British Comedy Hour".to_string(),
            media_type: "serialized".to_string(),
            is_live: true,
        },
        ChannelInfo {
            id: "weather-vibes".to_string(),
            name: "Weather Channel".to_string(),
            media_type: "marathon".to_string(),
            is_live: true,
        },
        ChannelInfo {
            id: "cult-movies".to_string(),
            name: "Cult Cinema".to_string(),
            media_type: "movies".to_string(),
            is_live: true,
        },
    ];
    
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
                    ChannelGrid {
                        channels: channels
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
                            to: Route::Player {},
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
    let scale = use_signal(|| TimelineScale::FourHours);
    let mut selected_channel = use_signal(|| Option::<String>::None);
    
    // Demo channels
    let channels = vec![
        ChannelInfo {
            id: "80s-anime".to_string(),
            name: "Classic Anime".to_string(),
            media_type: "serialized".to_string(),
            is_live: true,
        },
        ChannelInfo {
            id: "90s-anime".to_string(),
            name: "90s Anime".to_string(),
            media_type: "serialized".to_string(),
            is_live: true,
        },
        ChannelInfo {
            id: "brit-comedy".to_string(),
            name: "British Comedy".to_string(),
            media_type: "serialized".to_string(),
            is_live: true,
        },
    ];
    
    // Demo schedule blocks
    let now = Utc::now();
    let blocks = vec![
        ScheduleBlockInfo {
            id: "block-1".to_string(),
            channel_id: "80s-anime".to_string(),
            title: "Urusei Yatsura".to_string(),
            start_time: now,
            end_time: now + Duration::minutes(30),
            duration_seconds: 1800,
            media_type: "episode".to_string(),
        },
        ScheduleBlockInfo {
            id: "block-2".to_string(),
            channel_id: "90s-anime".to_string(),
            title: "Sailor Moon".to_string(),
            start_time: now,
            end_time: now + Duration::minutes(30),
            duration_seconds: 1800,
            media_type: "episode".to_string(),
        },
        ScheduleBlockInfo {
            id: "block-3".to_string(),
            channel_id: "brit-comedy".to_string(),
            title: "IT Crowd".to_string(),
            start_time: now,
            end_time: now + Duration::minutes(30),
            duration_seconds: 1800,
            media_type: "episode".to_string(),
        },
    ];
    
    rsx! {
        Layout {
            main {
                class: "guide",
                
                // Upper Section: PIP + Status
                section {
                    class: "guide-upper",
                    
                    PipPlayer {
                        channel_id: selected_channel.read().clone(),
                        channel_name: selected_channel.read().as_ref().map(|id| {
                            channels.iter()
                                .find(|c| c.id == *id)
                                .map(|c| c.name.clone())
                                .unwrap_or_else(|| id.clone())
                        }),
                        is_demo: true,
                    }
                    
                    StatusFrame {
                        channel_count: channels.len(),
                        selected_channel: selected_channel.read().as_ref().map(|id| {
                            channels.iter()
                                .find(|c| c.id == *id)
                                .map(|c| c.name.clone())
                                .unwrap_or_else(|| id.clone())
                        }),
                        current_show: Some("Demo Program".to_string()),
                        progress: Some(25.0),
                        time_info: Some("7:30 / 30:00".to_string()),
                    }
                }
                
                // Lower Section: Schedule Grid
                section {
                    class: "guide-lower",
                    GuideGrid {
                        channels: channels,
                        blocks: blocks,
                        scale: scale.read().clone(),
                        selected_channel: selected_channel.read().clone(),
                        on_channel_select: move |id: String| selected_channel.set(Some(id)),
                    }
                }
            }
        }
    }
}

/// Individual channel page
#[component]
pub fn Channel(id: String) -> Element {
    // Find channel info (in real app, fetch from API)
    let channel_name = match id.as_str() {
        "80s-anime" => "Classic Anime Hour",
        "90s-anime" => "90s Anime Block",
        "brit-comedy" => "British Comedy Hour",
        "weather-vibes" => "Weather Channel",
        "cult-movies" => "Cult Cinema",
        _ => "Unknown Channel",
    };
    
    rsx! {
        Layout {
            main {
                class: "channel",
                
                div {
                    class: "channel-header",
                    h2 { "{channel_name}" }
                    span {
                        class: "channel-id",
                        "{id}"
                    }
                }
                
                div {
                    class: "player-container",
                    div {
                        class: "video-wrapper",
                        TestCard {
                            channel_name: channel_name.to_string(),
                            program_name: Some("Now Playing".to_string()),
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
                            "Demo Program"
                        }
                    }
                }
                
                div {
                    class: "channel-schedule",
                    h3 { "Up Next" }
                    div {
                        class: "schedule-list",
                        p { "Schedule coming soon..." }
                    }
                }
            }
        }
    }
}

/// Player page - regular layout with video player and controls
#[component]
pub fn Player() -> Element {
    let mut selected_channel = use_signal(|| Option::<String>::None);
    let mut is_playing = use_signal(|| false);

    rsx! {
        Layout {
            main {
                class: "player",

                div {
                    class: "player-main",

                    // Video container with controls
                    div {
                        class: "video-container",

                        // Video player
                        if selected_channel.read().is_some() {
                            TestCard {
                                channel_name: selected_channel.read().clone().unwrap_or_else(|| "Player".to_string()),
                                program_name: Some("Now Playing".to_string()),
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
                                "▶ Play"
                            }
                            button {
                                class: "btn",
                                onclick: move |_| is_playing.set(false),
                                "⏸ Pause"
                            }
                            button {
                                class: "btn",
                                onclick: move |_| {
                                    is_playing.set(false);
                                    selected_channel.set(None);
                                },
                                "⏹ Stop"
                            }

                            // Channel selector
                            select {
                                class: "channel-select",
                                onchange: move |evt| {
                                    let value = evt.value();
                                    if value.is_empty() {
                                        selected_channel.set(None);
                                    } else {
                                        selected_channel.set(Some(value));
                                    }
                                },
                                option { value: "", "Select Channel..." }
                                option { value: "80s-anime", "Classic Anime Hour" }
                                option { value: "90s-anime", "90s Anime Block" }
                                option { value: "brit-comedy", "British Comedy Hour" }
                                option { value: "weather-vibes", "Weather Channel" }
                                option { value: "cult-movies", "Cult Cinema" }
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
                                p { "Channel: {channel}" }
                                p { "Status: " if *is_playing.read() { "Playing" } else { "Paused" } }
                            } else {
                                p { "Select a channel to start watching" }
                            }
                        }

                        h3 { "System Info" }
                        div {
                            class: "system-info",
                            div {
                                class: "info-row",
                                span { class: "label", "Time:" }
                                span { class: "value", "--:--" }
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
