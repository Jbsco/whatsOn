/*******************************************************************************
 *  Web Module - Web server and interface for whatsOn
 *
 *  Serves the Dioxus WASM frontend (built by `dx build --platform web`)
 *  alongside REST API, media streaming, and WebSocket endpoints.
 ******************************************************************************/

pub mod admin;
pub mod api;
pub mod browse;
pub mod capacity;
pub mod clients;
pub mod config_api;
pub mod handlers;
pub mod library_search;
mod matroska_subtitles;
pub mod queue;
pub mod sessions;
pub mod shared_encode;
pub mod streaming;
mod subtitle_choice;
pub mod subtitle_files;
pub mod weather_api;
pub mod websocket;

use axum::{
    routing::{delete, get},
    Router,
};
use std::net::SocketAddr;
use std::path::PathBuf;
use tower_http::{cors::CorsLayer, services::ServeDir, trace::TraceLayer};
use tracing::info;

use crate::shared_state::SharedAppState;

/// Re-export shared state as AppState for web module
pub type AppState = SharedAppState;

/// Start the web server
pub async fn start_server(state: AppState, port: u16) -> crate::Result<()> {
    // Sweep client artifacts that don't match this build — the server only
    // ever offers the client version it matches.
    clients::cleanup_outdated();
    let app = create_router(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    info!("Starting web server on http://{}", addr);
    info!("Access locally at http://localhost:{}", port);

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    // ConnectInfo gives the management fence (#66) the client's real peer address
    // (whatsOn serves clients directly — no reverse proxy in the deployment).
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;

    Ok(())
}

/// Create the router with all routes
fn create_router(state: AppState) -> Router {
    // #66: warn once about allowlist entries that can never match
    for entry in &state.config.app.management_networks {
        if !admin::entry_is_valid(entry) {
            tracing::warn!(
                "management_networks entry {:?} is not a valid CIDR/IP — it will never match",
                entry
            );
        }
    }

    // The MUTATING surface (#66): behind the OPTIONAL management-network
    // fence (off when the list is empty — the norm for this deployment;
    // account auth #70 is the preferred enforcement). Watch endpoints
    // deliberately live on the open router below — a bad allowlist can
    // cost you the config tab, never the picture.
    let gated = Router::new()
        .route(
            "/api/schedule/refresh",
            axum::routing::post(api::refresh_schedule),
        )
        .route(
            "/api/config",
            get(config_api::get_config).put(config_api::put_config),
        )
        .route(
            "/api/config/validate",
            axum::routing::post(config_api::validate_config),
        )
        .route(
            "/api/config/apply",
            axum::routing::post(config_api::apply_config),
        )
        .route(
            "/api/config/slug-preview",
            axum::routing::post(config_api::slug_preview),
        )
        .route("/api/config/export", get(config_api::export_config))
        .route("/api/config/saved", get(config_api::get_saved_config))
        .route("/api/transcode/capacity", get(capacity::get_capacity))
        .route(
            "/api/transcode/selftest",
            axum::routing::post(capacity::post_selftest),
        )
        .route("/api/weather/places", get(weather_api::find_places))
        .route("/api/sessions", axum::routing::post(sessions::open_session))
        .route(
            "/api/sessions/present",
            axum::routing::post(sessions::present),
        )
        .route(
            "/api/sessions/handoff",
            axum::routing::post(sessions::hand_off),
        )
        .route("/api/queue/seek", axum::routing::post(queue::seek))
        .route("/api/queue", axum::routing::post(queue::enqueue))
        .route(
            "/api/queue/files",
            axum::routing::post(queue::enqueue_files),
        )
        .route("/api/queue/order", axum::routing::put(queue::reorder))
        .route("/api/queue/start", axum::routing::post(queue::start))
        .route(
            // #73/#39: player-reported advancement (ended/skip). Gated with
            // the other queue mutations; note for #70 — a fenced-out viewer
            // of the queue channel cannot advance it (session roles fix
            // this properly).
            "/api/queue/advance",
            axum::routing::post(queue::advance),
        )
        .route("/api/queue/pause", axum::routing::post(queue::pause))
        .route("/api/queue/:uid", delete(queue::remove))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            admin::management_gate,
        ));

    // API + WebSocket routes (these take priority over static files)
    let mut router = Router::new()
        .route("/health", get(api::health))
        .route("/api/weather", get(weather_api::get_weather))
        .route("/api/admin/check", get(admin::admin_check))
        .route("/api/channels", get(api::list_channels))
        .route("/api/channels/:channel_id/schedule", get(api::get_schedule))
        .route(
            "/api/channels/:channel_id/current",
            get(api::get_current_media),
        )
        .route("/api/media/:media_id", get(api::get_media_info))
        .route("/api/library", get(queue::list_library))
        .route("/api/browse", get(browse::browse))
        .route("/api/queue", get(queue::get_queue))
        .route("/api/sessions", get(sessions::list_sessions))
        // #105: client-side player diagnostics -> journal (watch surface;
        // it must work for any viewer whose player needs to narrate)
        .route("/api/queue/diag", axum::routing::post(queue::diag))
        .route("/api/clients", get(clients::list_clients))
        .route("/install.sh", get(clients::install_sh))
        .route("/install.ps1", get(clients::install_ps1))
        .route("/clients/:filename", get(clients::download_client))
        .route("/api/stream/:channel_id", get(streaming::stream_channel))
        // Direct Play: raw original file bytes (range-supported) for the native
        // client's player — no transcode. Watch surface, ungated like /api/stream.
        .route("/api/raw/:channel_id", get(streaming::serve_raw))
        // #186: viewing leases — how Direct Play clients stay visible to
        // active_streams while their transfers are cache-idle, and web queue
        // viewers between burst refills (#113).
        .route(
            "/api/viewing/:uid",
            axum::routing::post(api::viewing_ping).delete(api::viewing_end),
        )
        .route(
            "/api/stream/:channel_id/tracks",
            get(streaming::stream_tracks),
        )
        .route("/ws", get(websocket::ws_handler))
        .route("/test/:channel_id", get(handlers::video_test_page))
        .route("/test/signal", get(streaming::test_signal))
        .merge(gated)
        .with_state(state);

    // Serve Dioxus WASM build output if available, otherwise show setup page
    if let Some(dist_path) = find_wasm_dist() {
        info!("Serving Dioxus web app from {:?}", dist_path);
        // Serve static assets (WASM, JS, CSS) from the dist directory
        router = router.nest_service("/assets", ServeDir::new(dist_path.join("assets")));
        router = router.nest_service("/wasm", ServeDir::new(dist_path.join("wasm")));
        // SPA fallback: serve index.html with 200 for all unmatched routes
        // so Dioxus client-side router handles /guide, /player, etc.
        // Read PER REQUEST (it's tiny): the web root is a release symlink on
        // deployed installs, and a startup-cached copy kept referencing the
        // OLD release's hashed assets after a symlink flip — browsers loaded
        // stale wasm until the next service restart.
        let index_path = dist_path.join("index.html");
        router = router.fallback(move || {
            let path = index_path.clone();
            async move {
                let html = match tokio::fs::read_to_string(&path).await {
                    Ok(html) => html,
                    Err(_) => "<h1>whatsOn</h1><p>index.html unavailable</p>".to_string(),
                };
                // Without this, browsers heuristically cache the shell HTML
                // and keep loading a previous release's hashed assets.
                (
                    [(axum::http::header::CACHE_CONTROL, "no-cache")],
                    axum::response::Html(html),
                )
            }
        });
    } else {
        info!("No WASM build found. Run 'dx build --platform web' to build the web frontend.");
        info!("API endpoints are still available at /api/*");
        router = router.fallback(handlers::setup_instructions);
    }

    router
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
}

/// Find the Dioxus WASM build output directory.
///
/// An explicit `WHATSON_WEB_ROOT` (set from `--web-root`) wins — deployed
/// installs point it at an absolute path like `/opt/whatson/current/web`.
/// Otherwise fall back to the in-tree build-output locations.
fn find_wasm_dist() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("WHATSON_WEB_ROOT") {
        let path = PathBuf::from(root);
        if path.join("index.html").exists() {
            return Some(path);
        }
        tracing::warn!(
            "WHATSON_WEB_ROOT={:?} has no index.html; falling back to autodetection",
            path
        );
    }
    let candidates = [
        "target/dx/whatson-web/release/web/public",
        "target/dx/whatson-web/debug/web/public",
        "target/dx/whatson/release/web/public",
        "target/dx/whatson/debug/web/public",
        "dist",
    ];
    for candidate in &candidates {
        let path = PathBuf::from(candidate);
        if path.join("index.html").exists() {
            return Some(path);
        }
    }
    None
}

/// Start web server in background task
pub async fn spawn_server(
    state: AppState,
    port: u16,
) -> crate::Result<tokio::task::JoinHandle<()>> {
    let handle = tokio::spawn(async move {
        if let Err(e) = start_server(state, port).await {
            tracing::error!("Web server error: {}", e);
        }
    });

    Ok(handle)
}
