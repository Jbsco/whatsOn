/*******************************************************************************
 *  Web Handlers - Serves the Dioxus web frontend
 *
 *  The Dioxus WASM app is built with `dx build --platform web` and served
 *  as static files via ServeDir. This module provides fallback handlers.
 ******************************************************************************/

use axum::extract::Path;
use axum::response::Html;

/// Fallback when Dioxus WASM build is not available
///
/// Shown at localhost:3000 when `dx build --platform web` hasn't been run.
/// API endpoints (/api/*) still function normally.
pub async fn setup_instructions() -> Html<&'static str> {
    Html(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>whatsOn v2.0 - Setup</title>
    <style>
        body { font-family: monospace; background: #1a1a2e; color: #e0e0e0;
               display: flex; align-items: center; justify-content: center;
               height: 100vh; margin: 0; }
        .setup { max-width: 600px; text-align: center; }
        h1 { color: #00d4ff; }
        code { background: #16213e; padding: 2px 8px; border-radius: 4px; }
        pre { background: #16213e; padding: 16px; border-radius: 8px;
              text-align: left; overflow-x: auto; }
        a { color: #00d4ff; }
    </style>
</head>
<body>
    <div class="setup">
        <h1>whatsOn v2.0</h1>
        <p>The Dioxus web frontend needs to be built.</p>
        <pre>rustup target add wasm32-unknown-unknown
cargo install dioxus-cli
dx build --platform web</pre>
        <p>Then restart the server. The web app will be served automatically.</p>
        <p>API is live: <a href="/api/channels">/api/channels</a></p>
    </div>
</body>
</html>"#,
    )
}

/// Diagnostic video test page — plain HTML, no WASM.
///
/// Access at `/test/{channel_id}` to test connectivity and video playback
/// on a given device/browser without Dioxus in the picture.
pub async fn video_test_page(Path(channel_id): Path<String>) -> Html<String> {
    Html(format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>whatsOn Diagnostic - {channel_id}</title>
    <style>
        body {{ background: #000; color: #fff; margin: 0; padding: 1rem;
               font-family: monospace; font-size: 0.85rem; }}
        button {{ font-size: 1.1rem; padding: 0.5rem 1rem; margin: 0.25rem;
                  background: #333; color: #0f0; border: 1px solid #0f0; }}
        #out {{ background: #111; color: #0f0; padding: 0.75rem;
                white-space: pre-wrap; min-height: 10rem; margin-top: 0.5rem; }}
        video {{ width: 100%; max-height: 30vh; background: #111; margin: 0.5rem 0; }}
        a {{ color: #0af; }}
    </style>
</head>
<body>
    <h2>Diagnostic: {channel_id}</h2>
    <div id="out">tap a button below...</div>

    <button onclick="testApi()">1. TEST API</button>
    <button onclick="testSignal()">2. FETCH SIGNAL</button>
    <button onclick="testStream()">3. FETCH STREAM</button>
    <br>
    <button onclick="playSignal()">4. PLAY SIGNAL</button>
    <button onclick="playStream()">5. PLAY STREAM</button>
    <br>
    <button onclick="playMSESignal()">6. MSE SIGNAL</button>

    <video id="vid" controls muted playsinline preload="none"
        style="display:none;"></video>

    <p><a href="/test/signal">Direct: /test/signal</a></p>
    <p><a href="/api/stream/{channel_id}">Direct: /api/stream/{channel_id}</a></p>

    <script>
    var out = document.getElementById('out');
    function log(msg) {{ out.textContent += '\n' + msg; out.scrollTop = out.scrollHeight; }}

    function testApi() {{
        out.textContent = '--- TEST API ---';
        log('GET /api/channels ...');
        fetch('/api/channels')
            .then(function(r) {{ log('status=' + r.status + ' type=' + r.headers.get('content-type')); return r.text(); }})
            .then(function(t) {{ log('body=' + t.substring(0, 200)); }})
            .catch(function(e) {{ log('ERROR: ' + e); }});
    }}

    function testSignal() {{
        out.textContent = '--- FETCH SIGNAL ---';
        log('GET /test/signal ...');
        fetch('/test/signal')
            .then(function(r) {{
                log('status=' + r.status);
                log('type=' + r.headers.get('content-type'));
                log('length=' + r.headers.get('content-length'));
                log('accept-ranges=' + r.headers.get('accept-ranges'));
                return r.blob();
            }})
            .then(function(b) {{ log('blob size=' + b.size + ' type=' + b.type); }})
            .catch(function(e) {{ log('ERROR: ' + e); }});
    }}

    function testStream() {{
        out.textContent = '--- FETCH STREAM ---';
        log('GET /api/stream/{channel_id} ...');
        var ctrl = new AbortController();
        setTimeout(function() {{ ctrl.abort(); }}, 5000);
        fetch('/api/stream/{channel_id}', {{ signal: ctrl.signal }})
            .then(function(r) {{
                log('status=' + r.status);
                r.headers.forEach(function(v, k) {{ log(k + ': ' + v); }});
                return r.blob();
            }})
            .then(function(b) {{ log('blob size=' + b.size + ' type=' + b.type); }})
            .catch(function(e) {{ log('fetch end: ' + e.name + ': ' + e.message); }});
    }}

    function playBlob(url, label) {{
        out.textContent = '--- PLAY ' + label + ' (blob URL) ---';
        var v = document.getElementById('vid');
        v.style.display = 'block';
        log('fetching ' + url + '...');

        fetch(url).then(function(r) {{
            log('HTTP ' + r.status);
            return r.blob();
        }}).then(function(blob) {{
            log('blob: ' + blob.size + ' bytes');
            var objUrl = URL.createObjectURL(blob);
            v.src = objUrl;
            v.onloadedmetadata = function() {{ log('evt: metadata ' + v.videoWidth + 'x' + v.videoHeight); }};
            v.oncanplay = function() {{ log('evt: canplay'); }};
            v.onplaying = function() {{ log('evt: playing'); }};
            v.onerror = function() {{ log('evt: error ' + (v.error ? v.error.code : '?')); }};
            v.load();
            v.play().then(function() {{ log('play() OK'); }}).catch(function(e) {{ log('play() FAIL: ' + e.message); }});
        }}).catch(function(e) {{ log('ERROR: ' + e); }});
    }}

    function playMSE(url, label) {{
        out.textContent = '--- PLAY ' + label + ' (MSE) ---';
        var v = document.getElementById('vid');
        v.style.display = 'block';

        if (!window.MediaSource) {{ log('MediaSource API not available!'); return; }}

        var mime = 'video/mp4; codecs="avc1.42C01E,mp4a.40.2"';
        log('MSE type supported: ' + MediaSource.isTypeSupported(mime));
        if (!MediaSource.isTypeSupported(mime)) {{
            mime = 'video/mp4; codecs="avc1.42E01E,mp4a.40.2"';
            log('fallback mime: ' + MediaSource.isTypeSupported(mime));
        }}

        var ms = new MediaSource();
        v.src = URL.createObjectURL(ms);
        log('MediaSource attached...');

        v.onerror = function() {{ log('VIDEO ERR: ' + (v.error ? v.error.code + ' ' + (v.error.message||'') : '?')); }};
        v.onloadedmetadata = function() {{ log('VIDEO metadata: ' + v.videoWidth + 'x' + v.videoHeight + ' dur=' + v.duration); }};
        v.oncanplay = function() {{ log('VIDEO canplay'); }};

        ms.addEventListener('sourceopen', function() {{
            log('sourceopen');
            try {{
                var sb = ms.addSourceBuffer(mime);
                log('SourceBuffer OK, mode=' + sb.mode);

                sb.addEventListener('update', function() {{ log('sb update'); }});
                sb.addEventListener('updateend', function() {{
                    log('sb updateend! buffered=' + (v.buffered.length > 0 ? v.buffered.end(0).toFixed(1) + 's' : 'none'));
                    try {{
                        if (ms.readyState === 'open') ms.endOfStream();
                        log('endOfStream OK');
                    }} catch(e) {{ log('endOfStream err: ' + e.message); }}
                    v.play().then(function() {{ log('PLAY OK!'); }}).catch(function(e) {{ log('play FAIL: ' + e.message); }});
                }});
                sb.addEventListener('error', function() {{ log('sb ERROR'); }});
                sb.addEventListener('abort', function() {{ log('sb abort'); }});

                log('fetching...');
                fetch(url).then(function(r) {{
                    log('HTTP ' + r.status);
                    return r.arrayBuffer();
                }}).then(function(buf) {{
                    log(buf.byteLength + ' bytes, appending...');
                    sb.appendBuffer(buf);
                    log('appendBuffer OK, sb.updating=' + sb.updating);
                    // Monitor: once buffer is filled, abort stuck update and force play
                    var checks = 0;
                    var mon = setInterval(function() {{
                        checks++;
                        var bufEnd = v.buffered.length > 0 ? v.buffered.end(0) : 0;
                        log('tick ' + checks + ': updating=' + sb.updating + ' ready=' + v.readyState + ' buf=' + bufEnd.toFixed(1));
                        if (bufEnd > 0) {{
                            clearInterval(mon);
                            log('buffer filled! aborting stuck update...');
                            try {{ sb.abort(); log('abort OK'); }} catch(e) {{ log('abort: ' + e.message); }}
                            try {{
                                if (ms.readyState === 'open') {{ ms.endOfStream(); log('endOfStream OK'); }}
                            }} catch(e) {{ log('endOfStream: ' + e.message); }}
                            log('ready=' + v.readyState + ' dur=' + v.duration);
                            // Force seek to kick decoder
                            v.currentTime = 0;
                            log('seeked to 0, ready=' + v.readyState);
                            // Delayed status checks
                            setTimeout(function() {{
                                log('500ms: ready=' + v.readyState + ' net=' + v.networkState + ' paused=' + v.paused + ' size=' + v.videoWidth + 'x' + v.videoHeight);
                                v.play().then(function() {{ log('PLAY OK!'); }}).catch(function(e) {{ log('play FAIL: ' + e.message); }});
                            }}, 500);
                            setTimeout(function() {{
                                log('2s: ready=' + v.readyState + ' time=' + v.currentTime.toFixed(2) + ' size=' + v.videoWidth + 'x' + v.videoHeight + ' paused=' + v.paused);
                            }}, 2000);
                            setTimeout(function() {{
                                log('5s: ready=' + v.readyState + ' time=' + v.currentTime.toFixed(2) + ' size=' + v.videoWidth + 'x' + v.videoHeight);
                            }}, 5000);
                        }}
                        if (checks > 15) clearInterval(mon);
                    }}, 500);
                }}).catch(function(e) {{ log('FETCH ERR: ' + e); }});
            }} catch(e) {{ log('addSourceBuffer ERR: ' + e.message); }}
        }});

        ms.addEventListener('error', function() {{ log('MS error'); }});
    }}

    function playSignal() {{ playBlob('/test/signal', 'SIGNAL'); }}
    function playStream() {{ playBlob('/api/stream/{channel_id}', 'STREAM'); }}
    function playMSESignal() {{ playMSE('/test/signal', 'SIGNAL'); }}
    </script>
</body>
</html>"#,
        channel_id = channel_id
    ))
}
