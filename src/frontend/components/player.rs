//! Video player component

use crate::frontend::api;
use crate::frontend::platform;
use dioxus::prelude::*;

/// Video player with controls and automatic error retry.
///
/// Tries direct `<video src>` first (fast, zero-latency on desktop browsers).
/// If the video stalls (readyState stays 0 — Firefox Android over HTTP LAN),
/// automatically falls back to MSE (Media Source Extensions) with chunked
/// streaming via ReadableStream.
#[component]
pub fn VideoPlayer(
    channel_id: String,
    #[props(default = true)] autoplay: bool,
    #[props(default = true)] show_controls: bool,
    #[props(default = false)] muted: bool,
) -> Element {
    let mut retry_count = use_signal(|| 0u32);
    let mut has_error = use_signal(|| false);

    let retry = retry_count();
    let stream_url = if retry == 0 {
        format!("{}/api/stream/{}", api::api_base_url(), channel_id)
    } else {
        format!("{}/api/stream/{}?r={}", api::api_base_url(), channel_id, retry)
    };
    let video_id = format!("video-player-{}", channel_id);
    let video_id_mse = video_id.clone();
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
                playsinline: true,
                preload: "auto",
                src: "{stream_url}",
                onmounted: move |_| {
                    let vid_id = video_id_mse.clone();
                    let url = stream_url.clone();
                    let auto = autoplay;
                    // Try direct <video src> first (fast on desktop).
                    // If readyState stays 0 after 3s (Firefox Android), switch to MSE.
                    let js = format!(
                        r#"(function() {{
    var v = document.getElementById('{vid}');
    if (!v) return;
    if (v._mseCleanup) {{ try {{ v._mseCleanup(); }} catch(e) {{}} }}

    // Try autoplay with the already-set src
    if ({auto}) v.play().catch(function() {{ v.muted=true; v.play().catch(function(){{}}); }});

    // Check if direct src works — if readyState advances, we're good
    var checks = 0;
    var srcCheck = setInterval(function() {{
        checks++;
        if (v.readyState > 0) {{
            // Direct src is working (desktop browsers)
            clearInterval(srcCheck);
            return;
        }}
        if (checks >= 6) {{
            // 3 seconds elapsed with readyState=0 — direct src failed.
            // Switch to MSE if available.
            clearInterval(srcCheck);
            startMSE(v, '{url}', {auto});
        }}
    }}, 500);

    function startMSE(v, url, auto) {{
        if (!window.MediaSource || !MediaSource.isTypeSupported('video/mp4; codecs="avc1.640028,mp4a.40.2"')) {{
            return; // No MSE support, stay with direct src
        }}

        var mime = 'video/mp4; codecs="avc1.640028,mp4a.40.2"';
        var ms = new MediaSource();
        var abortCtrl = new AbortController();
        v.src = URL.createObjectURL(ms);

        v._mseCleanup = function() {{
            abortCtrl.abort();
            try {{ if (ms.readyState === 'open') ms.endOfStream(); }} catch(e) {{}}
        }};

        ms.addEventListener('sourceopen', function() {{
            var sb;
            try {{ sb = ms.addSourceBuffer(mime); }} catch(e) {{ return; }}

            var started = false;
            var queue = [];
            var appending = false;

            function tryAppend() {{
                if (appending || queue.length === 0) return;
                if (ms.readyState !== 'open') return;
                appending = true;
                try {{ sb.appendBuffer(queue.shift()); }} catch(e) {{ appending = false; }}
            }}

            // Poll for buffer fill — workaround for Firefox Android where
            // sb.updating stays true and updateend never fires
            var poll = setInterval(function() {{
                if (started) {{ clearInterval(poll); return; }}
                if (v.buffered.length > 0 && v.buffered.end(0) > 0.1) {{
                    started = true;
                    clearInterval(poll);
                    try {{ v.currentTime = 0; }} catch(e) {{}}
                    if (auto) v.play().catch(function() {{ v.muted=true; v.play().catch(function(){{}}); }});
                }}
            }}, 200);

            // Standard updateend path (Chrome/Safari/desktop Firefox)
            sb.addEventListener('updateend', function() {{
                appending = false;
                if (!started && v.buffered.length > 0 && v.buffered.end(0) > 0.1) {{
                    started = true;
                    clearInterval(poll);
                    if (auto) v.play().catch(function() {{ v.muted=true; v.play().catch(function(){{}}); }});
                }}
                tryAppend();
            }});

            fetch(url, {{ signal: abortCtrl.signal }}).then(function(r) {{
                if (!r.ok || !r.body) {{
                    v.dispatchEvent(new Event('error'));
                    return;
                }}
                var reader = r.body.getReader();
                function pump() {{
                    reader.read().then(function(result) {{
                        if (result.done) {{
                            var fin = setInterval(function() {{
                                if (!sb.updating && queue.length === 0) {{
                                    clearInterval(fin);
                                    try {{ if (ms.readyState === 'open') ms.endOfStream(); }} catch(e) {{}}
                                }}
                            }}, 100);
                            return;
                        }}
                        queue.push(result.value);
                        tryAppend();
                        pump();
                    }}).catch(function() {{}});
                }}
                pump();
            }}).catch(function(e) {{
                if (e.name !== 'AbortError') v.dispatchEvent(new Event('error'));
            }});
        }});
    }}
}})()"#,
                        vid = vid_id,
                        url = url,
                        auto = if auto { "true" } else { "false" },
                    );
                    document::eval(&js);
                },
                onerror: move |_| {
                    has_error.set(true);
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
