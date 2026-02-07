/*******************************************************************************
 *  Player State - Playback state management
 ******************************************************************************/

use crate::core::media::MediaItem;
use crate::schedule_engine::generator::ScheduleBlock;
use chrono::{DateTime, Duration, Utc};

/// Current playback state
#[derive(Debug, Clone)]
pub enum PlaybackState {
    Idle,
    Playing {
        block: ScheduleBlock,
        media: MediaItem,
        position: Duration,
        started_at: DateTime<Utc>,
    },
    Paused {
        block: ScheduleBlock,
        media: MediaItem,
        position: Duration,
    },
    Buffering,
}

/// Player controller for managing playback
pub struct PlayerController {
    state: PlaybackState,
}

impl PlayerController {
    pub fn new() -> Self {
        Self {
            state: PlaybackState::Idle,
        }
    }

    pub fn state(&self) -> &PlaybackState {
        &self.state
    }

    /// Start playing a block
    pub fn play_block(&mut self, block: ScheduleBlock) {
        self.state = PlaybackState::Playing {
            block: block.clone(),
            media: block.primary_media.clone(),
            position: Duration::zero(),
            started_at: Utc::now(),
        };
    }

    /// Update playback position
    pub fn update_position(&mut self, position: Duration) {
        if let PlaybackState::Playing {
            position: ref mut pos,
            ..
        } = self.state
        {
            *pos = position;
        }
    }

    /// Pause playback
    pub fn pause(&mut self) {
        if let PlaybackState::Playing {
            block,
            media,
            position,
            ..
        } = &self.state
        {
            self.state = PlaybackState::Paused {
                block: block.clone(),
                media: media.clone(),
                position: *position,
            };
        }
    }

    /// Resume playback
    pub fn resume(&mut self) {
        if let PlaybackState::Paused {
            block,
            media,
            position,
        } = &self.state
        {
            self.state = PlaybackState::Playing {
                block: block.clone(),
                media: media.clone(),
                position: *position,
                started_at: Utc::now() - *position,
            };
        }
    }

    /// Stop playback
    pub fn stop(&mut self) {
        self.state = PlaybackState::Idle;
    }

    /// Check if current media should advance
    pub fn should_advance(&self) -> bool {
        if let PlaybackState::Playing {
            position, media, ..
        } = &self.state
        {
            *position >= media.duration
        } else {
            false
        }
    }

    /// Get current position as timestamp within media
    pub fn current_timestamp(&self) -> Duration {
        match &self.state {
            PlaybackState::Playing { position, .. } => *position,
            PlaybackState::Paused { position, .. } => *position,
            _ => Duration::zero(),
        }
    }
}

impl Default for PlayerController {
    fn default() -> Self {
        Self::new()
    }
}
