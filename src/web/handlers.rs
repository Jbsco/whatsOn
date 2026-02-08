/*******************************************************************************
 *  Web Handlers - Serves the Dioxus WASM frontend
 ******************************************************************************/

use axum::response::Html;

/// Serve the Dioxus web app index page
///
/// This loads the pre-built WASM bundle from `target/dx/`.
/// Build with: `dx build --platform web`
pub async fn dioxus_index() -> Html<String> {
    Html(DIOXUS_INDEX_HTML.to_string())
}

/// HTML shell that loads the Dioxus WASM app
const DIOXUS_INDEX_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>whatsOn v2.0 - TV Scheduler</title>
    <link rel="stylesheet" href="/assets/dioxus/whatson.css" />
    <script type="module">
        import init from '/assets/dioxus/whatson.js';
        init('/assets/dioxus/whatson_bg.wasm');
    </script>
</head>
<body>
    <div id="main"></div>
</body>
</html>"##;
