//! Simplified Dioxus Frontend for whatsOn
//!
//! Phase 3: Single Rust codebase for web (WASM) and desktop (native)

use dioxus::prelude::*;

pub mod types;

use types::{ChannelInfo, TimelineScale};

/// Main App component with routing
#[component]
pub fn App() -> Element {
    rsx! {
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

/// Launch the Dioxus application
pub fn launch_app() {
    dioxus::launch(App);
}

/// Home page component showing channel grid
#[component]
pub fn Home() -> Element {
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
    ];

    rsx! {
        div {
            class: "home-container",

            header {
                class: "app-header",
                h1 { "whatsOn" }
                p { "Your Personal TV Station" }
            }

            div {
                class: "quick-actions",
                Link {
                    to: Route::Guide {},
                    class: "action-btn",
                    "Channel Guide"
                }
            }

            div {
                class: "channel-grid",
                h2 { "Channels" }

                div {
                    class: "channels-list",
                    for channel in channels {
                        Link {
                            to: Route::Channel { id: channel.id.clone() },
                            class: "channel-card",

                            div {
                                class: "channel-info",
                                h3 { "{channel.name}" }
                                span {
                                    class: "channel-type",
                                    "{channel.media_type}"
                                }
                                if channel.is_live {
                                    span {
                                        class: "live-badge",
                                        "LIVE"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Channel Guide page component
#[component]
pub fn Guide() -> Element {
    let _timeline_scale = use_signal(|| TimelineScale::FourHours);

    rsx! {
        div {
            class: "guide-container",

            header {
                class: "page-header",
                Link {
                    to: Route::Home {},
                    class: "back-btn",
                    "Back"
                }
                h1 { "Channel Guide" }
            }

            div {
                class: "guide-content",
                p { "Channel Guide coming soon with Dioxus!" }
                p { "This will show the proportional schedule grid." }
            }
        }
    }
}

/// Channel page component
#[component]
pub fn Channel(id: String) -> Element {
    rsx! {
        div {
            class: "channel-page",

            header {
                class: "page-header",
                Link {
                    to: Route::Home {},
                    class: "back-btn",
                    "Back"
                }
                h1 { "Channel: {id}" }
            }

            div {
                class: "player-container",

                // Demo test card
                div {
                    class: "test-card",

                    div {
                        class: "color-bars",
                        div { class: "bar white" }
                        div { class: "bar yellow" }
                        div { class: "bar cyan" }
                        div { class: "bar green" }
                        div { class: "bar magenta" }
                        div { class: "bar red" }
                        div { class: "bar blue" }
                    }

                    div {
                        class: "test-card-overlay",
                        p { "Channel: {id}" }
                        p { "DEMO MODE" }
                    }
                }
            }
        }
    }
}

/// Full-screen player page
#[component]
pub fn Player() -> Element {
    rsx! {
        div {
            class: "player-page fullscreen",

            div {
                class: "fullscreen-player",

                div {
                    class: "fullscreen-test-card",

                    div {
                        class: "smpte-bars",
                        div { class: "bar", style: "background: #ffffff;" }
                        div { class: "bar", style: "background: #ffff00;" }
                        div { class: "bar", style: "background: #00ffff;" }
                        div { class: "bar", style: "background: #00ff00;" }
                        div { class: "bar", style: "background: #ff00ff;" }
                        div { class: "bar", style: "background: #ff0000;" }
                        div { class: "bar", style: "background: #0000ff;" }
                        div { class: "bar", style: "background: #000000;" }
                    }

                    div {
                        class: "player-overlay",
                        Link {
                            to: Route::Home {},
                            class: "close-btn",
                            "Exit"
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
        div {
            class: "config-page",

            header {
                class: "page-header",
                Link {
                    to: Route::Home {},
                    class: "back-btn",
                    "Back"
                }
                h1 { "Configuration" }
            }

            div {
                class: "config-content",
                p { "Configuration panel coming soon!" }
            }
        }
    }
}
