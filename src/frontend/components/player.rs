//! Video player component

use crate::frontend::api;
use dioxus::prelude::*;

/// Video player with controls
#[component]
pub fn VideoPlayer(
    channel_id: String,
    #[props(default = true)] autoplay: bool,
    #[props(default = true)] show_controls: bool,
    #[props(default = false)] muted: bool,
) -> Element {
    let stream_url = format!("{}/api/stream/{}", api::api_base_url(), channel_id);
    let video_id = format!("video-player-{}", channel_id);
    let video_id_play = video_id.clone();

    rsx! {
        div {
            class: "video-wrapper",

            video {
                id: "{video_id}",
                class: "video-element",
                controls: show_controls,
                autoplay: autoplay,
                muted: muted,
                src: "{stream_url}",
                preload: "auto",
                playsinline: true,
                onmounted: move |_| {
                    if autoplay {
                        let vid_id = video_id_play.clone();
                        let js = format!(
                            "var v = document.getElementById('{}'); if(v) v.play().catch(function(){{}});",
                            vid_id
                        );
                        document::eval(&js);
                    }
                },
            }
        }
    }
}


/// PIP (Picture-in-Picture) player component
#[component]
pub fn PipPlayer(
    channel_id: Option<String>,
    channel_name: Option<String>,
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
                    VideoPlayer {
                        channel_id: id,
                        show_controls: false,
                        muted: muted_value,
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
