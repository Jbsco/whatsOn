/*******************************************************************************
 *  whatsOn v2.0 - TV Scheduler
 *  Television broadcast station emulator with time-based scheduling
 ******************************************************************************/

/// Build identity baked by build.rs: `git describe --tags --always --dirty`,
/// the same string deploy.sh uses to name /opt/whatson/releases/<name> — the
/// page footer, /health, and the release dir always agree.
pub const BUILD_VERSION: &str = match option_env!("WHATSON_GIT_VERSION") {
    Some(v) => v,
    None => "unknown",
};

pub mod core;
pub mod frontend;

#[cfg(not(target_arch = "wasm32"))]
pub mod indexer;
#[cfg(feature = "native-player")]
pub mod player;
#[cfg(not(target_arch = "wasm32"))]
pub mod schedule_engine;
#[cfg(not(target_arch = "wasm32"))]
pub mod shared_state;
#[cfg(not(target_arch = "wasm32"))]
pub mod utils;
#[cfg(not(target_arch = "wasm32"))]
pub mod web;

pub use core::*;
#[cfg(not(target_arch = "wasm32"))]
pub use indexer::*;
#[cfg(not(target_arch = "wasm32"))]
pub use schedule_engine::*;
#[cfg(not(target_arch = "wasm32"))]
pub use shared_state::*;
#[cfg(not(target_arch = "wasm32"))]
pub use utils::*;
#[cfg(not(target_arch = "wasm32"))]
pub use web::*;

use thiserror::Error;

#[derive(Error, Debug)]
pub enum WhatsOnError {
    #[error("Configuration error: {0}")]
    Config(String),

    #[error("Media indexing error: {0}")]
    Indexing(String),

    #[error("Schedule generation error: {0}")]
    Scheduling(String),

    #[cfg(not(target_arch = "wasm32"))]
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("FFmpeg error: {0}")]
    FFmpeg(String),

    #[error("Parse error: {0}")]
    Parse(String),

    #[error("Channel not found: {0}")]
    ChannelNotFound(String),

    #[error("Media not found: {0}")]
    MediaNotFound(String),
}

pub type Result<T> = std::result::Result<T, WhatsOnError>;
