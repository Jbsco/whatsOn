/*******************************************************************************
 *  Web Module - Web server and interface for whatsOn
 ******************************************************************************/

pub mod api;
pub mod dioxus;
pub mod handlers;
pub mod streaming;
pub mod websocket;

use axum::{
    routing::{get, get_service},
    Router,
};
use std::net::SocketAddr;
use tower_http::{cors::CorsLayer, services::ServeDir, trace::TraceLayer};
use tracing::info;

use crate::shared_state::SharedAppState;

/// Re-export shared state as AppState for web module
pub type AppState = SharedAppState;

/// Start the web server
pub async fn start_server(state: AppState, port: u16) -> crate::Result<()> {
    let app = create_router(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    info!("Starting web server on http://{}", addr);
    info!("Access locally at http://localhost:{}", port);

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

/// Create the router with all routes
fn create_router(state: AppState) -> Router {
    Router::new()
        // Dioxus SPA — serves the index.html for all page routes
        .route("/", get(handlers::dioxus_index))
        .route("/guide", get(handlers::dioxus_index))
        .route("/channel/:channel_id", get(handlers::dioxus_index))
        .route("/player", get(handlers::dioxus_index))
        .route("/config", get(handlers::dioxus_index))
        // API endpoints
        .route("/api/channels", get(api::list_channels))
        .route("/api/channels/:channel_id/schedule", get(api::get_schedule))
        .route(
            "/api/channels/:channel_id/current",
            get(api::get_current_media),
        )
        .route("/api/media/:media_id", get(api::get_media_info))
        .route("/api/stream/:channel_id", get(streaming::stream_channel))
        // WebSocket for real-time updates
        .route("/ws", get(websocket::ws_handler))
        // Dioxus WASM assets (built by `dx build --platform web`)
        .nest_service("/assets", get_service(ServeDir::new("target/dx/whatson/release/web/public/assets")))
        // Add middleware
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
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
