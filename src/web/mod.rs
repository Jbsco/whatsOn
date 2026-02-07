/*******************************************************************************
 *  Web Module - Web server and interface for whatsOn
 ******************************************************************************/

pub mod handlers;
pub mod api;
pub mod websocket;

use axum::{
    routing::{get, get_service},
    Router,
};
use std::net::SocketAddr;
use tower_http::{cors::CorsLayer, services::ServeDir, trace::TraceLayer};
use tracing::info;

use crate::core::config::AppConfig;
use crate::indexer::database::MediaDatabase;
use crate::shared_state::SharedAppState;

/// Re-export shared state as AppState for web module
pub type AppState = SharedAppState;

/// Start the web server
pub async fn start_server(
    config: AppConfig,
    db: MediaDatabase,
    port: u16,
) -> crate::Result<()> {
    let state = AppState::new(config, db);
    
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
        // Main pages
        .route("/", get(handlers::index))
        .route("/guide", get(handlers::tv_guide))
        .route("/channel/:channel_id", get(handlers::channel_view))
        .route("/player", get(handlers::player_view))
        .route("/config", get(handlers::config_view))
        
        // API endpoints
        .route("/api/channels", get(api::list_channels))
        .route("/api/channels/:channel_id/schedule", get(api::get_schedule))
        .route("/api/channels/:channel_id/current", get(api::get_current_media))
        .route("/api/media/:media_id", get(api::get_media_info))
        
        // WebSocket for real-time updates
        .route("/ws", get(websocket::ws_handler))
        
        // Static files
        .nest_service("/static", get_service(ServeDir::new("static")))
        
        // Add middleware
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Start web server in background task
pub async fn spawn_server(
    config: AppConfig,
    db: MediaDatabase,
    port: u16,
) -> crate::Result<tokio::task::JoinHandle<()>> {
    let handle = tokio::spawn(async move {
        if let Err(e) = start_server(config, db, port).await {
            tracing::error!("Web server error: {}", e);
        }
    });
    
    Ok(handle)
}
