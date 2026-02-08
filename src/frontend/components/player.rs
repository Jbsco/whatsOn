//! Video player component

use crate::frontend::api;
use crate::frontend::platform;
use dioxus::prelude::*;

/// Video player with controls and automatic error retry
#[component]
pub fn VideoPlayer(
    channel_id: String,
    #[props(default = true)] autoplay: bool,
    #[props(default = true)] show_controls: bool,
    #[props(default = false)] muted: bool,
) -> Element {
    // Retry counter appended to URL to force reload on error
    let mut retry_count = use_signal(|| 0u32);
    let mut has_error = use_signal(|| false);

    let retry = retry_count();
    let stream_url = if retry == 0 {
        format!("{}/api/stream/{}", api::api_base_url(), channel_id)
    } else {
        format!("{}/api/stream/{}?r={}", api::api_base_url(), channel_id, retry)
    };
    let video_id = format!("video-player-{}", channel_id);
    let video_id_play = video_id.clone();
    let error_state = *has_error.read();

    rsx! {
        div {
            class: "video-wrapper",

            if error_state {
                div {
                    class: "video-standby",
                    "Please stand by"
                }
            }

            video {
                id: "{video_id}",
                class: if error_state { "video-element video-hidden" } else { "video-element" },
                controls: show_controls,
                autoplay: autoplay,
                muted: muted,
                src: "{stream_url}",
                preload: "auto",
                playsinline: true,
                onmounted: move |_| {
                    if autoplay {
                        let vid_id = video_id_play.clone();
                        // Try unmuted first; if blocked by autoplay policy (mobile),
                        // fall back to muted playback — user can unmute via controls
                        let js = format!(
                            "var v = document.getElementById('{}'); if(v) v.play().catch(function(){{ v.muted=true; v.play().catch(function(){{}}); }});",
                            vid_id
                        );
                        document::eval(&js);
                    }
                },
                onerror: move |_| {
                    has_error.set(true);
                    // Retry after 5 seconds (block may have transitioned), cap at 20
                    if retry_count() < 20 {
                        spawn(async move {
                            platform::sleep_secs(5).await;
                            has_error.set(false);
                            retry_count.set(retry_count() + 1);
                        });
                    }
                },
                onplaying: move |_| {
                    has_error.set(false);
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
