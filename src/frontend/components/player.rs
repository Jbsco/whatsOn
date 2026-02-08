//! Video player component

use dioxus::prelude::*;

/// Video player with controls
#[component]
pub fn VideoPlayer(
    channel_id: String,
    #[props(default = false)] autoplay: bool,
    #[props(default = true)] show_controls: bool,
) -> Element {
    let mut is_tuned = use_signal(|| false);

    rsx! {
        div {
            class: "video-wrapper",

            video {
                id: "video-player-{channel_id}",
                controls: show_controls,
                autoplay: autoplay,
            }

            // Tune-in overlay (shown until user clicks)
            if !*is_tuned.read() {
                div {
                    class: "tune-in-overlay",
                    button {
                        class: "tune-in-btn",
                        onclick: move |_| is_tuned.set(true),
                        "Tune In"
                    }
                }
            }
        }
    }
}

/// PIP (Picture-in-Picture) player component
#[component]
pub fn PipPlayer(
    channel_id: Option<String>,
    channel_name: Option<String>,
    #[props(default = false)] is_demo: bool,
) -> Element {
    let mut muted = use_signal(|| false);
    let muted_value = *muted.read();

    rsx! {
        div {
            class: "pip-frame",

            // PIP Header
            div {
                class: "pip-header",
                span {
                    class: "pip-label",
                    "Preview"
                }
                span {
                    class: "channel-indicator",
                    if let Some(name) = channel_name.clone() {
                        "{name}"
                    } else {
                        "Select a channel"
                    }
                }
            }

            // PIP Video Container
            div {
                class: "pip-video-container",

                if let Some(id) = channel_id.clone() {
                    if is_demo {
                        super::TestCard {
                            channel_name: channel_name.clone().unwrap_or_else(|| "Demo".to_string()),
                            program_name: Some("Demo Mode".to_string()),
                            is_pip: true,
                        }
                    } else {
                        VideoPlayer {
                            channel_id: id,
                            autoplay: true,
                            show_controls: false,
                        }
                    }
                } else {
                    // Placeholder when no channel selected
                    div {
                        class: "pip-placeholder",
                        span {
                            class: "placeholder-text",
                            "Select a channel to preview"
                        }
                    }
                }
            }

            // PIP Controls
            div {
                class: "pip-controls",
                button {
                    class: "btn btn-small",
                    onclick: move |_| muted.set(!muted_value),
                    if muted_value {
                        "Unmute"
                    } else {
                        "Mute"
                    }
                }
                Link {
                    to: crate::frontend::Route::Player {},
                    class: "btn btn-small",
                    "Fullscreen"
                }
            }
        }
    }
}
