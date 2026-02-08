/*******************************************************************************
 *  Web Handlers - Serves the Dioxus web frontend
 *
 *  The Dioxus WASM app is built with `dx build --platform web` and served
 *  as static files via ServeDir. This module provides fallback handlers.
 ******************************************************************************/

use axum::response::Html;

/// Fallback when Dioxus WASM build is not available
///
/// Shown at localhost:3000 when `dx build --platform web` hasn't been run.
/// API endpoints (/api/*) still function normally.
pub async fn setup_instructions() -> Html<&'static str> {
    Html(r#"<!DOCTYPE html>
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
</html>"#)
}
