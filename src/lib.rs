/*******************************************************************************
 *  whatsOn v2.0 - TV Scheduler
 *  Television broadcast station emulator with time-based scheduling
 ******************************************************************************/

pub mod core;
pub mod demo;
pub mod frontend;
pub mod indexer;
#[cfg(feature = "native-player")]
pub mod player;
pub mod schedule_engine;
pub mod shared_state;
pub mod utils;
pub mod web;

pub use core::*;
pub use demo::*;
pub use indexer::*;
pub use schedule_engine::*;
pub use shared_state::*;
pub use utils::*;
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
